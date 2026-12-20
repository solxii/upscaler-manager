# Upscaler Manager

<img src="assets/icons/icon-128.png" width="96" align="right" alt="">

A small app for the upscalers in your games. Made for handhelds and TV PCs first, and
just as usable with a mouse and keyboard. Linux first. Part of
[SOLXII](https://solxii.github.io/).

Two things a game might need, and this does both. Sometimes it needs
[**OptiScaler**](https://github.com/optiscaler/OptiScaler), so its existing DLSS option
can drive FSR or XeSS instead. Sometimes it just needs a **newer DLL** — a later DLSS,
FSR or XeSS build dropped in place. Either way you see exactly what will change before
anything is written, and everything is reversible.

> Windows is supported as the secondary target; macOS runs the UI. **This project is
> heavily AI-assisted** — see [How this project is built](#how-this-project-is-built).

![The game gallery](docs/screenshots/gallery-dark.png)

<sub>Rendered from the running app against a sample library.</sub>

## Get it

Download the archive for your platform from the
[latest release](https://github.com/solxii/upscaler-manager/releases/latest) and
run it. One self-contained binary: no runtime to install, and nothing written outside
the folder you unpacked and your config directory.

```bash
unzip UpscalerManager-<version>-linux-x64.zip -d ~/Apps/UpscalerManager
cd ~/Apps/UpscalerManager && chmod +x UpscalerManager && ./UpscalerManager
```

On Windows run `UpscalerManager.exe`. When a new version is out, **Settings → Updates**
says so, and nothing is installed until you press the button. The update runs without a
terminal, so it works in Steam Gaming Mode. Updates normally follow releases only. If you
want to try changes early, **Settings → Updates** can also offer testing builds; they are
marked as not recommended, may break, and are made for Linux x64 only.

## What it does

**Your games, from every launcher.** Steam (Flatpak too), Heroic, Lutris, Epic, GOG,
Xbox, EA, Battle.net and Ubisoft. Each game shows its cover art, the upscalers it already
ships with, and whether OptiScaler is installed. Games with Easy Anti-Cheat, BattlEye or
Denuvo Anti-Cheat are tagged, and a filter can hide them. Three views, Gallery, Grid and
List, all reachable by controller: D-pad to move, A to open, X to install, Y to play,
bumpers for sections, triggers for filters.

**One page per game, with one main button**, at the lower right. It installs OptiScaler
with the default setup for your device, becomes *Update* once something is installed, and
its menu holds *Install and play*, *Play*, *Check with Doctor* and *Remove OptiScaler*. Everything else sits in the
*Advanced* section below, on the same page: the OptiScaler version (stable, beta and
nightly in one list), the upscaler, the FSR 4 options when FSR 4 is picked, and one row
per swappable DLL, reading `DLSS 310.1.0.0 → 310.9.1.0`.

**Builds come from four places**, and each row says which: your other games, the
OptiScaler releases already downloaded, files you import (DLLs or zips), and the
[DLSS Swapper](https://github.com/beeradmoore/dlss-swapper) archive of shipped builds.
Only the last needs the network, and it can be switched off.

**FSR has a guard nothing else has.** AMD split the FidelityFX runtime in SDK 2.0.0 —
a loader plus one module per effect — and made the loader compatible with the old
filename, so `amd_fidelityfx_dx12.dll` means two incompatible things. Both sides are
read out of the binaries, and a swap across that line is refused rather than left to
break the game silently. FSR 4 lives in a module most games do not ship at all, so a
swap cannot reach it; that is a separate, set-aware action (below), or OptiScaler's job.

**Stable, beta or nightly.** The install screen switches between OptiScaler's releases,
its pre-releases and its daily builds from
[`optiscaler/OptiScaler-nightly`](https://github.com/optiscaler/OptiScaler-nightly), each
with its own version list. Every source's list is refreshed in the background when the
app starts, and again by *Settings → Updates → Check for updates*, so a screen opens on current
versions.

**FSR 4 without OptiScaler.** A game on the SDK 2 split gets the FSR 4 upscaler under
its own name. A game on the SDK 1 runtime gets AMD's SDK 2 loader under the old name,
which AMD documents as compatible with it, with the FSR 4 upscaler and the frame
generation module beside it; where no loader is at hand the upscaler stands in alone, and
the page warns before you confirm that the game's own frame generation will not work. The
builds come from the same sources as the omniloader's, less the driver-style ones, and
the files are the ones the app already holds: the OptiScaler release's loader and
frame generation module, or DLLs you imported. It is refused while OptiScaler is
installed in the game, and OptiScaler is refused while it is in place. Not yet tried on a
real game: see [docs/fidelityfx.md](docs/fidelityfx.md).

**Installing shows the diff first.** Pick the release and the upscaler; everything else
has a default and lives under *Advanced*. The preview lists the exact files that will be
placed and the exact `OptiScaler.ini` keys that will change, and updates as you change
the options. Whatever is already there is backed up to a per-game store first, so
**Remove** puts it back. A game with anti-cheat gets a warning before anything else.

**Community FSR 4 builds.** The app can offer FSR 4 builds made by the community, picked
for your GPU where they are made per GPU: the
[FSR 4 shader overrides](https://github.com/zgauthier2000/fsr4-shader-performance-overrides)
and [OptiScaler-Extras](https://github.com/Optiscaler-Client/Optiscaler-Extras). They appear
under *FSR 4 from* once their source is switched on under *Settings → Network*. They are
third-party files, not AMD's, and the app says which source each one comes from.

**FSR 4 through AMD's own driver files, if you have them.** These are optional and
bring-your-own: the app never downloads them. On Linux there is no AMD driver for
OptiScaler to find them in, so you import them (*Settings → Files you import → AMD driver
files*) and *FSR 4 from* then offers them by the FSR version they carry. On Windows your
installed driver already provides them.
- **The model** can be picked at install for OptiScaler 10 and newer (`[FSR] Fsr4Model`),
  and changed later in OptiScaler's overlay.
- **Forcing FSR 4** on a GPU OptiScaler does not list is written under the name each
  release reads: `Fsr4GpuSupport` (10), `Fsr4ForceModel` (0.9.5) or
  `Fsr4ForceEnableInt8` (older).

**Several FSR builds, switchable in-game.** Under *FSR 4 from*, tick
any number of builds from every source that is on: OptiScaler's own, the community
builds, the DLLs you imported. The
[omniloader](native/omniloader/README.md) takes the place of OptiScaler's FSR upscaler,
loads them all, and lists every version they offer in OptiScaler's overlay under
*FFX Upscaler*, so you can compare them without restarting the game. The first build
ticked is the one the game starts on. AMD driver files can go behind it too, so two driver versions can be compared in
one session. OptiScaler's FSR 4 model choice and preset fixes do not reach builds behind
it yet.

**Works without its window.** `UpscalerManager --help` lists the command line, and
`upscaler-mcp` is an [MCP server](docs/mcp.md): an AI assistant can read your library and,
only if you start it with `--allow-changes`, install or remove things for you.

**On a Steam Deck**, add it as a non-Steam game and use it in Gaming Mode.

## What it will and will not download

The app needs the internet to fetch OptiScaler and upscaler builds, and it never hides
when it does. Every host it talks to is listed in [docs/network.md](docs/network.md) and
under **Settings → Network**, where each optional source has its own switch. No
telemetry, no accounts.

The line is **redistributable or not**. Vendors publish the DLSS, FSR and XeSS SDK
libraries so they can ship inside games, and OptiScaler's releases bundle AMD's signed
FidelityFX DLLs on the same basis — those are fetched for you.

A binary its owner does not distribute separately is **never** downloaded, bundled or
linked. AMD's FSR 4 driver files are the example: `amdxcffx64.dll` (DirectX 12) and
`amdvkffx64.dll` (Vulkan) ship only inside the Adrenalin driver package, so they are
strictly bring-your-own. *Settings → Files you import → AMD driver files* takes them
from AMD's installer, an unpacked driver folder or the files themselves, checks that each
is AMD's driver file (it hands FSR 4 out through `UpdateFfxApiProvider`), and keeps one
copy per version.

Three third-party sources are listed by name under **Settings → Network**, each with
its own switch. None is mirrored here, and each is used only when you pick one of its
builds:

- **DLSS Swapper archive** (on by default) — a mirror rather than the publisher, so it
  is labelled as one on every row and checked against the hashes its index publishes.
- **OptiScaler-Extras** (on by default) — community FSR 4 builds from
  [`Optiscaler-Client/Optiscaler-Extras`](https://github.com/Optiscaler-Client/Optiscaler-Extras).
- **FSR 4 shader overrides** (off by default) — community builds from
  [`zgauthier2000/fsr4-shader-performance-overrides`](https://github.com/zgauthier2000/fsr4-shader-performance-overrides),
  made from AMD's FSR 4 DLL (MIT, in AMD's SDK) and released under the GPL. Checked
  against the SHA-256 GitHub publishes before they replace anything.

## Build and test

You need Rust 1.90 or newer. On Linux you also need the development packages for
fontconfig, xkbcommon, Wayland and udev.

```bash
cargo build --release              # target/release/UpscalerManager and upscaler-mcp
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
native/omniloader/build.sh test    # the omniloader (MinGW-w64), tested under Wine
```

If `native/omniloader/out/omniloader.dll` exists when you build, it goes inside the app.

| Crate | What it is |
| --- | --- |
| `crates/upscaler-core` | Everything except the window: scanning, PE reading, install, backup, swap, downloads. |
| `crates/upscaler-manager` | The app (Slint) and its command line. |
| `crates/upscaler-mcp` | The [MCP server](docs/mcp.md). |

CI runs on Linux, Windows and macOS for every push. A push to `main` with `[release]`
in the commit message publishes a release. A push to a `claude/` or `feature/` branch
with `[testing]` in the message publishes a pre-release for testers.

[`DESIGN.md`](DESIGN.md) is the design contract: colours, type, spacing, and how UI
text is written. If a screen disagrees with it, the screen is wrong.
[`docs/contributing.md`](docs/contributing.md) is for contributors.
[`docs/fidelityfx.md`](docs/fidelityfx.md) and [`docs/swapping.md`](docs/swapping.md)
explain two decisions that need more than a code comment.

Up to v0.36.0 the app was written in C# with Avalonia. Version 0.37.0 is a rewrite in
Rust. It keeps your settings, backups and downloads, and v0.36.0 updates itself to it.

## How this project is built

This project is **heavily AI-assisted**. Most of the code was written by
[Claude](https://www.anthropic.com/claude) working from direction, review and hardware
testing by the maintainer. Stated plainly so you can judge for yourself:

- Every change is covered by a test suite that must pass on Linux, Windows and macOS before a
  release publishes, and the screenshots are rendered from
  the real window rather than mocked.
- Anything touching your game files goes through the backup-and-manifest layer, and the
  app shows the file and `.ini` changes before writing them.
- Several bugs were found by rendering screenshots and reading them; the commit history
  records those rather than hiding them.
- None of that makes it infallible. Bugs are the maintainer's responsibility — report
  them and they get fixed. **Settings → Open the log folder**; attaching that file helps
  most.

## Supporting the project

Optional, and nothing in the app is gated behind it. Channels are in
**[DONATE.md](DONATE.md)** — currently [Ko-fi](https://ko-fi.com/B2W426SLFP).

## Attribution & license

**License: [GPL-3.0-or-later](LICENSE).**

Upscaler Manager is built on the work of others and preserves their attribution:

- The reused service layer comes from
  **[OptiScaler Client](https://github.com/Optiscaler-Client/Optiscaler-Client)**,
  originally by **[Agustín Montaña (Agustinm28)](https://github.com/Agustinm28)**. It
  was taken from a personal fork of that project, which has since been realigned with
  upstream and carries nothing of its own.
- The mod this app configures is **OptiScaler**, by the
  [upstream OptiScaler team](https://github.com/optiscaler/OptiScaler).
- The swapper's design and its download archive come from
  **[DLSS Swapper](https://github.com/beeradmoore/dlss-swapper)**, by
  **[Brad Moore (beeradmoore)](https://github.com/beeradmoore)** and its contributors —
  also GPL-3.0. No code was copied; what was taken is the swappable set, the
  hash-then-extract download discipline, and the archive of vendor builds this app links
  to and does not mirror. The years of collecting those builds are the part that could
  not be reimplemented.

This program is distributed in the hope that it will be useful, but **WITHOUT ANY
WARRANTY**; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A
PARTICULAR PURPOSE. See the GNU General Public License for more details.
