<p align="center"><img src="assets/logo.svg" width="112" alt="MapScraper logo"></p>

<h1 align="center">MapScraper</h1>

<p align="center"><b>Extract every asset a Source Engine / Garry's Mod map depends on, ready for the Steam Workshop.</b></p>

<p align="center">
  <a href="https://github.com/Augaton/mapscrapper/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Augaton/mapscrapper?color=2f9e63"></a>
  <a href="https://github.com/Augaton/mapscrapper/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/Augaton/mapscrapper/total?color=2f9e63"></a>
  <a href="https://github.com/Augaton/mapscrapper/actions/workflows/ci.yml"><img alt="Tests" src="https://img.shields.io/github/actions/workflow/status/Augaton/mapscrapper/ci.yml?branch=main&label=tests"></a>
  <img alt="Platforms: Windows and Linux" src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-0078d4">
  <img alt="Written in Rust" src="https://img.shields.io/badge/rust-stable-b7410e">
  <img alt="License: ISC" src="https://img.shields.io/badge/license-ISC-blue">
</p>

<p align="center">
  <a href="https://github.com/Augaton/mapscrapper/releases/latest"><b>Download</b></a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#using-the-interface">Interface</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#security-and-privacy">Security</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/gui-form-dark.png">
    <img src="assets/gui-form-light.png" width="760" alt="MapScraper's interface in a browser: the map to choose among the recent ones, the action to run (analyse, extract, publish, update) and its options">
  </picture>
</p>

MapScraper reads a map's `.vmf`, its compiled `.bsp`, or both, works out every material, texture, model, sound,
soundscape, particle and misc file it needs, and copies them into a folder (and optionally a `.gma`) that is ready to be
published. Whatever it cannot find is reported together with **who uses it**, down to the Hammer entity. You drive it from a
page in your browser or from the console.

## Why MapScraper

- **It finds everything.** Brushes, displacements, props, sprites, sounds and soundscripts, soundscapes, particle systems,
  instances, I/O parameters, `lua_run` code, and what the compiled BSP carries (entities, material table, static props,
  embedded pakfile). Only the model skins the map really uses are copied.
- **It tells you what is broken.** Every missing file comes with its chain of referrers, up to the entity id, name and position
  (or the brush id) so that a broken reference can be fixed instead of guessed.
- **It knows the workshop.** Installed addons are indexed: files they provide become *required items*, can be extracted
  (`--from-workshop`) or left out (`--exclude-workshop`), and the tool suggests which items already hold files you are about to ship.
- **It is ready to publish.** Native `.gma` writer, whitelist enforced, files a `.gma` cannot hold embedded in the BSP,
  `addon.json`, and an optional texture optimiser and BSP compressor to shrink the addon.
- **It is quick and careful.** An analysis takes a few seconds, updates are incremental, `--watch` follows your compiles, and the
  maps it reads are treated as untrusted input (see [Security and privacy](#security-and-privacy)).

## Quick start

1. **Download** the program from the [latest release](https://github.com/Augaton/mapscrapper/releases/latest): `MapScraper.exe`
   for Windows, `mapscraper-linux-x64.tar.gz` for Linux. Each file comes with a `.sha256`: check it with
   `certutil -hashfile MapScraper.exe SHA256` (Windows) or `sha256sum -c mapscraper-linux-x64.tar.gz.sha256` (Linux).
   Windows also has `MapScraper-Setup.exe`, an installer that needs no administrator rights: it installs into
   `%LOCALAPPDATA%\Programs\MapScraper`, adds the Start menu entry (and, if you tick them, a Desktop shortcut and the right-click
   entry) and an *Installed apps* entry to uninstall. Your settings are kept on uninstall.
2. **Windows:** double-click the exe (or the Start menu entry of the installer): the [interface](#using-the-interface) opens in
   your browser. To use the console instead, start it from a terminal, or **drag a `.vmf` / `.bsp` onto the exe**. Settings can also add
   an *Extract with MapScraper* entry to the right-click menu of those files.
   **Linux:** `tar -xzf mapscraper-linux-x64.tar.gz`, then `./mapscraper --gui` for the interface, `./mapscraper` for the console menu
   (or `./mapscraper map.vmf --dry-run`).
3. **Pick what you want** in the interface or the menu. It is in English or French depending on the system (`--lang en|fr`),
   and the Garry's Mod folder is found through Steam, then remembered (`--game <dir>` to give it).

From source (a stable [Rust toolchain](https://rustup.rs), Windows or Linux): `cargo run --release --manifest-path rust/Cargo.toml -- map.vmf`. On Linux the settings live in
`~/.config/MapScraper/config.json` and the workshop cache in `~/.cache/MapScraper` (`XDG_CONFIG_HOME` / `XDG_CACHE_HOME` are honoured).
The Explorer right-click menu is Windows-only.

## Using the interface

Start it with `mapscraper --gui`, or double-click the exe under Windows (the console window closes once the page has opened). A page opens in your
browser. It is served by the program itself, on your machine only: see [Security and privacy](#security-and-privacy).

**Pick a map and what to do.** The map is one of those you used last, a file you browse to, or a path you paste. Then choose to analyse it
(reports, nothing is copied), extract it, prepare its publication, or update an earlier extraction. Each choice sets the options, folded under *Options*
where you can tick them yourself. A panel next to the form always says what *Start* will do: the map, the action, the options and the output folder.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/gui-publish-dark.png">
    <img src="assets/gui-publish-light.png" width="760" alt="The options of a publication, then the workshop title, description, tags and icon, and the game and output folders">
  </picture>
</p>

**Prepare the publication.** Building a `.gma` shows the workshop title, description, tags and icon, which are remembered per map for the next
time. The game folder is found through Steam. The output goes to a folder named after the map, in the folder the program was started from
(a double-click uses `MapScraper` in your user folder); the *Output folder* field chooses another.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/gui-result-dark.png">
    <img src="assets/gui-result-light.png" width="760" alt="The end of an analysis: the log with the counts of materials and textures, the total size, the largest files and the missing files, then the buttons to open the report or to extract the map">
  </picture>
</p>

**Follow the run.** The page shows the step the run is in and how far it is (the copy, the BSP compression, the texture optimisation, the `.gma`), then four figures
(files, size, missing files, warnings); the log, folded under the form, keeps the summary of the console, and the report says who uses each missing file.
When it ends, buttons open the report and the output folder, and after an analysis one extracts the map right away. Changing anything in the form
brings the summary back in place of the result.

The interface runs exactly the code of the console, so the files, the reports and what is remembered in `config.json` are the same. It does not
have the watch mode, the optimiser on a folder, the settings or the question above 1 GB (the log still says how much will be copied and where, and
the free-space check stays). The `FR` / `EN` buttons switch the language, remembered like `--lang`. A notice appears when a newer version is
published: it is the update check of the console, the only network access, and `--no-check-updates` turns it off. Quitting during a run asks first,
because it stops the run: files are written under a temporary name then renamed, so none is left truncated, and the next run starts from a cleared
folder. Quit with the button, or close the tab: the program ends by itself after three minutes without the page. If the browser does not open,
the address to open is printed in the console.

## In the console

The menu offers analysis, extraction, publication, incremental update, watch mode, a one-question-per-option mode, the texture
optimiser on any folder, and the settings. The map list holds the maps you used last, then the most recent VMFs of the same
folders, then (if there is room) the newest compiled `.bsp` of the game's `maps` folder: a map you only have as a `.bsp` is one
choice away.

<p align="center"><img src="assets/screenshot-menu.png" width="640" alt="MapScraper start menu in a terminal: the actions on offer, then the list of recent maps"></p>

<p align="center"><img src="assets/screenshot-analysis.png" width="820" alt="Result of an analysis of gm_construct: counts of materials, textures and models, total size, largest files and a hint about big textures"></p>

An **analysis** resolves every dependency and writes the reports without copying anything. Above, `gm_construct`: 125 files,
99 MB, and a hint that two 21 MB textures would shrink with the optimiser. After an analysis the tool offers to extract the map
right away.

Before anything is written, the tool tells you how much it is going to copy and **where**, asks above 1 GB, and checks the
free disk space. The output goes to `./<mapname>/`, relative to the **current folder** of the program (`--out` chooses another
one). That folder must be dedicated to MapScraper: it is cleared on every run, and the tool refuses to clear a folder that
contains anything it did not create, so keep your workshop icon and other files outside of it.

The publication questions (title, description, tags, a 512x512 `.jpg` icon) are remembered per map in `config.json`: the next
publication of the same map is Enter four times. `-` empties the description or the icon.

## Reports

Every run writes `<mapname>_report.txt` and `<mapname>_report.html` (the HTML one is opened at the end of an interactive run;
`--no-open` or Settings turn that off). The visual report has the sizes per category, the largest files, the workshop items
involved with links, what changed since the previous run, and above all the **missing files with who uses them**:

```console
materials/models/ares/book_a_07.vmt
    used by models/ares/book_a_open.mdl  ←  prop_static #27125 at (5614 -2674 -5017.32)
materials/hina/climbing_wall_base_ao_2k.vtf
    used by materials/hina/bs_hp_concretewall00_tb2.vmt  ←  brush #2095091 (func_detail #2113427)
```

The chain goes up to the Hammer entity (id, targetname, position: click the position in the HTML report to copy it, then
*View > Go to Coordinates* in Hammer) or to the brush id.

The compiled map is checked too: a BSP older than its VMF, without lighting, or whose cubemaps were never built is pointed out before you
publish it.

**Renamed maps.** `buildcubemaps` stores the cubemaps under the name the map has at that time, and the game looks for them under its current name: a
BSP renamed afterwards can lose its reflections. An extraction repairs it by itself: the BSP of the output holds the cubemaps the map asks for under both
names (the materials of the map keep pointing to the old one), and the source BSP is left as it is. The summary says when this was done.

## Command line

Give any option and no question is asked, which is what scripts want. Values can be written `--out dir` or `--out=dir`; an
unknown option is an error, so a typo never runs a different job than the one asked for.

```console
mapscraper "C:\maps\gm_mymap.vmf" --optimize-textures --compress-bsp --gma
mapscraper --bsp "C:\...\garrysmod\maps\gm_mymap.bsp" --dry-run --strict --json result.json
mapscraper "C:\maps\gm_mymap.vmf" --watch          (re-extracts after every compile, Ctrl+C to stop)
```

Every on/off option has a `--no-<option>` form. `mapscraper --help` prints the same list as the tables below.

**Input and output**

| Option | |
|---|---|
| `--game <dir>` | `garrysmod` folder (auto-detected through Steam, then remembered) |
| `--vmf <file>` / `--bsp <file>` | map source / compiled map. With a VMF, `maps/<name>.bsp` is picked up automatically |
| `--out <dir>` | output folder (default `./<mapname>`) |
| `--all` \| `--materials --models --sounds --publish` | what to extract (default: everything) |
| `--dry-run` | analyse and write the reports only, copy nothing |
| `--gui` | open the graphical interface in the browser (with `--lang`, `--game` and a map, nothing else) |
| `--incremental` | keep the output folder: copy only new / changed files, delete the ones the map no longer needs |
| `--watch` | stay open and re-extract incrementally every time the VMF / BSP changes (never builds a `.gma`: refused together with `--gma`) |
| `--all-skins` | copy the materials of every model skin (default: only the skins the map uses) |

**Workshop**

| Option | |
|---|---|
| `--no-workshop` | do not index the installed workshop addons |
| `--from-workshop` | extract files that only exist inside installed workshop addons (`.gma`, including LZMA-compressed ones) |
| `--exclude-workshop <ids\|all>` | do not copy files these workshop items already provide: they become *required items* |

**Size**

| Option | |
|---|---|
| `--optimize-textures`, `--max-texture <px>` | re-encode big textures (see [Shrinking the addon](#shrinking-the-addon)) |
| `--keep-normals` | never DXT-compress normal / bump maps, only cap their size |
| `--threads <n>` | worker threads of the texture optimiser and of the BSP compression (default: CPU count − 1, max 8) |
| `--compress-bsp` | LZMA-compress the BSP (see [Shrinking the addon](#shrinking-the-addon)); load the map once in game before publishing |
| `--optimize <folder>` | only run the texture optimiser on an existing folder |

**Publishing**

| Option | |
|---|---|
| `--gma`, `--split-mb <n>` | build `<output>.gma` (or `_part1.gma`, `_part2.gma`… of at most *n* MB) |
| `--gma-from <dir>` | build the `.gma` of a folder this tool wrote (its `addon.json` inside), as it is now, so a file replaced after the extraction (say `maps/<name>.bsp`) is the one packed |
| `--title <text>`, `--tags a,b` | addon title (default: the map name) and workshop tags (two at most) |
| `--description <text>`, `--icon <file>` | description written in `addon.json` and the `.gma`; icon (a 512x512 JPEG, checked at start) used in the `gmpublish` command printed at the end |

**Scripts and comfort**

| Option | |
|---|---|
| `--strict` | exit code **2** when files are missing or a warning was raised (0 = fine, 1 = the run failed) |
| `--json <file>` | write the full result of the run (stats, missing files and who uses them, workshop items, warnings…) as JSON |
| `--lang en\|fr`, `--no-open`, `--yes` | language · do not open the visual report · do not ask before big copies |
| `--no-check-updates` | do not look for a new version at start (see [Security and privacy](#security-and-privacy)) |
| `--install-context-menu` / `--uninstall-context-menu` | "Extract with MapScraper" on right-click on `.vmf` / `.bsp` files (per-user registry keys, also in Settings) |
| `--save-defaults` | remember the current options as defaults |
| `--no-wait` | do not wait for Enter at the end |

### Configuration

Defaults live in `%APPDATA%\MapScraper\config.json` (Linux: `~/.config/MapScraper/config.json`); the Settings menu edits every one of them.

```json
{
  "gamepath": "D:\\Steam\\steamapps\\common\\GarrysMod\\garrysmod",
  "lang": "fr",
  "defaults": { "optimizeTextures": true, "maxTexture": 2048, "keepNormals": true, "compressBsp": true,
                "incremental": true, "excludeWorkshop": ["3556917354"], "gma": false, "tags": ["roleplay"], "openReport": true,
                "checkUpdates": true }
}
```

The file can be edited by hand. If it is ever not valid JSON, the tool does not overwrite it silently: it keeps your text as
`config.json.broken-<time>` next to it, says so, and starts from the defaults.

| Environment | |
|---|---|
| `MAPSCRAPER_CONFIG` | path of the config file (default `%APPDATA%\MapScraper\config.json`, on Linux `$XDG_CONFIG_HOME/MapScraper/config.json`) |
| `MAPSCRAPER_LANG` | language when neither `--lang` nor the config sets one (`en` / `fr`) |
| `MAPSCRAPER_OFFLINE=1` | never touch the network |
| `DEBUG=1` | print the full stack trace of an error |

Exit codes: **0** done, **1** error (bad argument, unreadable map, full disk…), **2** `--strict` and files were missing or a
warning was raised. In `--watch`, each cycle prints only what *changed*: the files that just became missing (with who uses them)
and the ones found again.

## What is detected

| Source | Extracted |
|---|---|
| Brushes, displacements, overlays, decals | materials (`.vmt`) and every texture they reference (`$basetexture`, `$bumpmap`, `$envmapmask`, `$detail`, HDR variants, `include`d patches, `$bottommaterial`…) |
| `skyname` | the 6 skybox faces (+ `_hdr` variants) |
| `prop_*`, `npc_*`, any key ending in `.mdl` | `.mdl .vvd .phy .ani .dx90.vtx`, the materials of the **skins actually used**, `$includemodel` animation models. Models without `.vvd` / `.vtx` are reported |
| `env_sprite`, `env_beam`, ropes, `env_smokestack`, `env_screenoverlay`, `env_projectedtexture`… | sprites (`.spr` / `.vmt`) and textures |
| `ambient_generic`, doors, buttons, trains… | sound files, plus **soundscripts** resolved through `maps/<map>_level_sounds.txt` and `scripts/game_sounds*.txt` |
| `env_soundscape*` | soundscapes (including nested `playsoundscape`) from `scripts/soundscapes_*.txt`, and their waves |
| `info_particle_system` | the `.pcf` defining each effect, then (the file is really parsed) only the materials and models of the particle systems the map uses and of their children; `maps/<map>_particles.txt` is generated when missing |
| `func_instance` | instance VMFs are merged recursively |
| I/O outputs, `lua_run` | asset paths passed as parameters (`SetModel`, `PlaySound`…) or written in Lua code |
| misc | `.nav`, `.ain`, `.lmp`, thumbnails, `.vcd` scenes, colour-correction `.raw`, vehicle scripts, `detail.vbsp`, `<map>_level_sounds.txt`, `soundscapes_<map>.txt` |
| **Compiled BSP** | entity lump, material table (texdata), static prop lump (with skins) and the embedded pakfile are read too, LZMA-compressed BSPs included. What the BSP already embeds (cubemaps, patched materials, packed content) is **not copied again**; the materials those embedded VMTs point to are |

Content is searched in the game folder, every legacy `addons/<name>/` folder, the paths from `cfg/mount.cfg` and
`download/`. References that cannot be found are sorted into:

- **stock**: present in the game's `*_dir.vpk` (skipped);
- **workshop**: provided by an installed workshop item, listed with its id / title / link as a *required item*
  (or extracted with `--from-workshop`);
- **not found**: broken references, or content you do not have.

### Skins

A model with 10 skins drags 10 sets of materials along. MapScraper reads the skin families of each `.mdl` and the `skin` of every
`prop_static` / entity (VMF and BSP static prop lump) and only copies the materials of the skins in use. Entities targeted by a
`Skin` input keep all their skins; use `--all-skins` if Lua changes skins at run time.

## Workshop and publishing

### Workshop-aware

Installed workshop addons (`steamapps/workshop/content/4000`, raw `.gma` and LZMA `_legacy.bin`, plus `addons/*.gma`) are
indexed once and cached (about 2 s, then about 80 ms). That is what powers the *required items* list, `--from-workshop` and
`--exclude-workshop`: if your map already depends on a content pack you published, `--exclude-workshop <its id>` leaves out
everything that pack provides and only ships the delta.

You do not have to guess which items to exclude: the summary and the reports list the installed items that **already hold files
your addon is about to ship** (same path, same size), with the size at stake, and print the exact option:

```console
💡 Installed workshop items already provide files this addon ships (1.20 GB in total). Leave them out with --exclude-workshop <id> (they become required items):
  4210 files    1.20 GB  https://steamcommunity.com/sharedfiles/filedetails/?id=3556917354  My Content Pack   → --exclude-workshop 3556917354
```

It is only a suggestion: an excluded item becomes a *required item* of your addon, which players then need to subscribe to.

### Publishing

- Files a workshop `.gma` is not allowed to contain (soundscapes, particle manifests, `_level_sounds.txt`, `.raw`…) are
  **embedded in the BSP** by a built-in pakfile writer, with no `bspzip` needed (Garry's Mod's own `bspzip` currently bloats BSPs
  by tens of MB).
- `addon.json` is written in the output folder; `--gma` builds the archive(s) natively (whitelist enforced, map first, optional
  splitting). Publish with `gmpublish.exe create -icon icon.jpg -addon <file.gma>` (`gmpublish_linux` on Linux), or `update -id <id> -addon <file.gma>` for an
  addon that is already on the workshop: the commands are printed at the end, with the
  path of your `--icon` when you gave one.
- The workshop takes addons of **around 4 GB** (Garry's Mod wiki, *Steam Workshop Rules*) and asks authors not to upload
  multi-part addons. An archive above that is flagged with what makes it smaller: `--optimize-textures`, `--compress-bsp`,
  `--exclude-workshop`. `--split-mb` stays available for other uses.
- All output paths are lowercased so the addon works on Linux servers.

## Shrinking the addon

Textures are almost always what makes a map addon huge. `--optimize-textures` re-encodes, in the output folder only, every
texture ≥ 1 MB that is stored **uncompressed** or is **larger than `--max-texture`** (default 2048 px):

- **lossless first**: a DXT5 texture whose alpha channel is 255 everywhere becomes DXT1 with exactly the same pixels (half the
  size, typically 10 % of a map's textures);
- opaque → **DXT1** (8× smaller than RGBA8888), with alpha → **DXT5** (4×); oversized ones are downscaled and get a fresh mip
  chain; work is spread over worker threads;
- `--keep-normals`: normal maps (VTF flag, `$bumpmap` references, `_n` / `_normal` names) stay uncompressed, only the size cap
  applies to them;
- animated textures, cubemaps, float / HDR and exotic formats are left untouched and listed in the report.

The codec is built in (no VTFEdit needed) and writes VTF 7.2. It is lossy (typically 40 dB PSNR, invisible in game), so it is
**off by default**.

`--compress-bsp` LZMA-compresses the BSP, which the engine reads as it is: its lumps, its game lump and the files of its pakfile, in
the layout of `bspzip -repack -compress`. It is lossless and built in, on Windows and Linux: neither `bspzip` (the one of Garry's Mod
cannot compress) nor BSPZIP++ is needed. Every block is decompressed and compared before it is kept. Sounds embedded in the BSP stay
uncompressed, because the engine sometimes plays ADPCM waves badly from a compressed pakfile.

With both and `--exclude-workshop`, a 3.3 GB extraction of a large RP map shrinks to about 1.6 GB.

## Security and privacy

MapScraper reads files it did not write (maps, models, particle files, workshop archives), so it treats them as untrusted:

- **Paths stay where they belong.** An asset path found in a map can never make the tool read outside the folders it searches nor
  write outside the output folder, and no command is ever run through a shell.
- **Sizes are never trusted.** Decompressing BSP data is capped (512 MiB), and a damaged entry of a BSP pakfile is reported and
  skipped instead of aborting the analysis or exhausting memory.
- **Text from a map is sanitised.** Control characters (terminal escape sequences) are removed before they reach the console or
  the reports, and everything written in the HTML report is escaped. The report also carries a Content-Security-Policy: only its
  own script can run, and it loads nothing from the network.
- **The interface is local and closed.** Its server listens on `127.0.0.1` only, on a free port. Every request of the page carries
  a random token. The address the program opens holds only a one-time code that the first load of the page trades for it, so what a
  process list shows of that address is worth nothing afterwards. The `Host` and `Origin` headers must be
  its own (another website, or a rebound DNS name, cannot drive it), the page carries a Content-Security-Policy, and the files it
  can open are the report and the output folder of the last run, never a path it sends.
- **Windows programs are called by absolute path** (`reg.exe`, `explorer.exe`), so a file planted next to a map cannot be run
  in their place.
- **Your files are protected.** The output folder is only cleared if it contains nothing but what MapScraper creates, and files
  are written under a temporary name then renamed, so an interrupted run never leaves a truncated file behind.

**Network.** The only access is the update check: at start, one `GET` of `package.json` on `raw.githubusercontent.com` (3 s
timeout, in the background). Only the version number in the answer is read and compared, and the request carries no map name nor
identifier (GitHub sees your IP address, as for any download). Turn it off with `--no-check-updates`, the Settings menu
(`checkUpdates`) or `MAPSCRAPER_OFFLINE=1`.

**Releases** (Windows and Linux) are built by GitHub Actions from the commit they are made of, after the tests passed on both
systems, started once as a smoke test, and published with their SHA-256. To report a vulnerability, please open an issue on
GitHub; for something sensitive, contact the maintainer through their GitHub profile.

## Development

```console
cargo test --manifest-path rust/Cargo.toml                 # unit tests and integration tests (synthetic game folder, BSP / GMA / LZMA / VTF / MDL fixtures, CLI end to end)
cargo clippy --all-targets --manifest-path rust/Cargo.toml # must stay clean (CI runs it with -D warnings)
cargo build --release --manifest-path rust/Cargo.toml      # → rust/target/release/mapscraper (mapscraper.exe on Windows)
node test/release.js                                       # the release logic (scripts/release.js; node without any dependency)
```

Source layout (`rust/src/`): `main.rs` + `cli.rs` / `cli_run.rs` (command line, menus, steps) · `scraper*.rs` (engine: `plan()` then
`execute()`) · `ui.rs` (prompts, progress bar, colours) · `report.rs` (text + HTML reports) · `i18n.rs` + `i18n_catalog.rs` (English / French) ·
`steam.rs` · `watch.rs` · `winshell.rs` · `bsp.rs` (BSP reader + pakfile writer) · `bsp_compress.rs` (BSP compression) · `gma.rs` (GMA reader + workshop index) · `lzma.rs` (LZMA decoder) ·
`publish.rs` (whitelist, `.gma` writer) · `vtf.rs` + `optimize.rs` (texture codec / optimiser) · `mdl.rs` · `pcf.rs` · `vpk.rs` · `kv.rs` · `keys.rs` ·
`prefetch.rs` (parallel first open of big file lists) · `paths.rs` (where the settings and the cache live). Outside the crate:
`scripts/release.js` (version and notes of a release) · `package.json` (only the version the installed programs read to check for updates) · `assets/` (logo and screenshots of this README).

### Releasing

There is nothing to tag and no version to edit. GitHub Actions (`.github/workflows/ci.yml`) runs `cargo test`, `cargo clippy` and the release tests on Windows and Linux for
every push to `main` and every pull request. When a push to `main` changes the program, the workflow then publishes it by itself:

1. **Plan.** `scripts/release.js` decides whether to release and under which version (below).
2. **Build.** On Windows `MapScraper.exe` and its installer `MapScraper-Setup.exe` (`installer/MapScraper.iss`, Inno Setup), on Linux `mapscraper-linux-x64.tar.gz`, each with its `.sha256`, each started once as a
   smoke test that checks the version it shows.
3. **Publish.** A commit `Release vX.Y.Z` sets the version in `package.json`, `rust/Cargo.toml`, `rust/Cargo.lock` and `CHANGELOG.md`, the tag `vX.Y.Z` is
   pushed, and the GitHub release is created with both files and the notes.

**What counts.** Only a change in `rust/src/`, `rust/Cargo.toml`, `rust/Cargo.lock` or `package.json` releases. Documentation, tests, assets and
CI files alone do not, and neither does a commit whose message contains `[skip release]`. A pending code change is never lost: a
later documentation push releases it.

**Which version.** The first release uses the version of `package.json`. After that the version is the last release raised by the
commit messages since then: `feat: ...` is a **minor** bump, `type!: ...` or a `BREAKING CHANGE:` line is a **major** one, anything
else is a **patch**. To choose another number, either set the version in `package.json` yourself (it is used as it is when it is higher
than the last release), or use *Actions → CI → Run workflow* and pick `patch`, `minor` or `major` (that button also releases when
only documentation changed).

**Notes.** Write them as you work under a `## Unreleased` heading in `CHANGELOG.md`: it is renamed to `## X.Y.Z - date` at release
time. Without one, the notes are the commit subjects since the last release. They always end with a link to the comparison with
the previous release.

The update notice of installed copies compares their version with the `package.json` on `main`, which the release commit keeps up to
date. The workflow needs *Settings → Actions → General → Workflow permissions → Read and write* (it pushes the release commit and the
tag), and a rule that lets it push to `main`. If a release fails after its tag was pushed, run the failed jobs again: only the missing
release page is created.

## License

Released under the ISC license, as declared in `package.json`.

## Author

Made by [@SpySpaille](https://github.com/SpySpaille).
