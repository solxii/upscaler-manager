<p align="center">
  <img src="assets/icons/icon-128.png" alt="" width="96">
</p>

# Upscaler Manager

<p align="center">
  A <a href="https://solxii.github.io">SOLXII</a> project · <em>Parva sed diuturna</em>
</p>
<p align="center">
  <a href="https://ko-fi.com/B2W426SLFP"><img src="https://ko-fi.com/img/githubbutton_sm.svg" alt="Support me on Ko-fi"></a>
</p>

Upscaler Manager adds [OptiScaler](https://github.com/optiscaler/OptiScaler) to your games,
or swaps their DLSS, FSR and XeSS DLLs for newer ones, and can put the originals back.
Made for handhelds and TV PCs first, usable with a mouse and keyboard. Linux first.

![The game gallery, rendered from the app against a made-up library](docs/screenshots/gallery-dark.png)

## What it does

- **Finds your games.** On Linux: Steam (Flatpak and Snap too), Heroic and Lutris. On
  Windows: Steam, Epic, GOG, Xbox, EA, Battle.net and Ubisoft. You can add your own folders.
- **Installs OptiScaler**, so a game's existing DLSS option can drive FSR or XeSS instead.
  Stable, beta and nightly releases are in one list.
- **Swaps a game's upscaler DLL** for another build: one from your other games, from a
  file you import, from an OptiScaler release or from the DLSS Swapper archive.
- **Shows what it will write.** A game's page lists the files to be placed and the
  `OptiScaler.ini` keys to be changed. The quick install in the library (**X** on a
  controller) goes ahead with the game's recipe without that list.
- **Backs up first.** Originals are kept outside the game folder, and **Remove** or
  **Undo** puts them back.
- **Warns about anti-cheat.** Games with Easy Anti-Cheat, BattlEye or Denuvo Anti-Cheat are
  tagged, can be hidden, and are changed only after you agree.
- **Offers FSR 4 choices.** Community FSR 4 builds, your own AMD driver files, several
  builds switchable in-game ([omniloader](native/omniloader/README.md)), or FSR 4
  [without OptiScaler](docs/fidelityfx.md#why-fsr-4-is-not-reachable-by-swapping-and-what-is).
- **Works from a controller, a command line, or an AI assistant**
  ([MCP server](docs/mcp.md), read-only unless you allow changes).

## What it doesn't do

- **It does not add upscaling to a game that has none.** It works with the upscalers a
  game already ships.
- **It does not get around anti-cheat.** Changing files of a protected game can get you
  banned in online play.
- **Linux comes first.** Windows works but has had little testing. On macOS the interface
  runs; managing games there is not a goal.
- **Controllers are read on Linux only.** Elsewhere use a mouse and keyboard.
- **Close the game before you change it.** The app refuses to swap a DLL in a game it sees
  running (Linux only). It does not refuse an OptiScaler install or removal.
- **It never downloads AMD's FSR 4 driver files** (see
  [what is never downloaded](#what-is-never-downloaded)).
- **It does not mix FidelityFX generations.** A swap that would leave a game without an
  upscaler is refused ([why](docs/fidelityfx.md)).
- **FSR 4 without OptiScaler has not been run against a real game.**
- **It does not set Nvidia driver DLSS presets** ([why](docs/swapping.md)).
- The interface is in English only.

## Download

You need:

- **Linux** (the main platform): x86-64, glibc 2.35 or newer and fontconfig. Current
  SteamOS, Bazzite, CachyOS and Ubuntu 22.04 or newer have both.
- **Windows**: 10 or 11, 64-bit.
- **macOS**: Apple silicon or Intel.

Get the archive for your system from the
[latest release](https://github.com/solxii/upscaler-manager/releases/latest):

| System | File |
| --- | --- |
| Linux, Steam Deck | `UpscalerManager-<version>-linux-x64.zip` |
| Windows | `UpscalerManager-<version>-win-x64.zip` |
| macOS, Apple silicon | `UpscalerManager-<version>-osx-arm64.zip` |
| macOS, Intel | `UpscalerManager-<version>-osx-x64.zip` |

Unpack all of it into a folder you will keep. There is no installer. GitHub lists a
SHA-256 digest beside each file on the release page; compare it with the output of
`sha256sum <file>` (Linux), `shasum -a 256 <file>` (macOS) or
`Get-FileHash <file>` (Windows PowerShell). The app's updater does this check itself.

### Linux desktop

```bash
unzip UpscalerManager-<version>-linux-x64.zip -d ~/Apps/UpscalerManager
~/Apps/UpscalerManager/UpscalerManager
```

After the first start it is in your application menu. Linux shows no warning about the
publisher. If a file manager does nothing when you open it, mark the file as executable
in its properties.

### Steam Deck or another handheld

1. In Desktop Mode, download the `linux-x64` archive and unpack it into a folder you will
   keep, for example `Apps/UpscalerManager` in your home folder.
2. Open `UpscalerManager` once.
3. In Steam, choose **Games → Add a Non-Steam Game to My Library** and tick *Upscaler
   Manager*.
4. Go back to Gaming Mode and start it from your library.

If you move the folder later, open the app once from its new place and add it to Steam
again. A handheld with Windows installs as below; add it to Steam the same way, and set
a Steam Input layout that moves the mouse and presses keys.

### Windows

Unpack the whole archive, then run `UpscalerManager.exe`. The app is not signed, so
Windows may say **Windows protected your PC** with an unknown publisher. Choose **More
info**, then **Run anyway**.

### macOS

Unpack the archive and open `UpscalerManager`. The app is not signed or notarized, so
macOS refuses the first time and says it could not verify that the app is free of malware
(or that the developer cannot be verified). Open **System Settings → Privacy & Security**,
and choose **Open Anyway** next to the message about UpscalerManager. On older macOS,
Control-click the file and choose **Open**.

## Usage

Open the app, choose a game and press the main button on its page, at the lower right.
It installs OptiScaler with the default setup for your device. The button becomes
*Update* when a newer version exists, and its menu holds *Install and play*,
*Check health*, *Play* and *Remove OptiScaler*. The *Advanced* section on the same page
has the version, the upscaler, the FSR 4 options and one row for each swappable DLL.

### Community and imported builds

Settings, Network has a switch for each third-party source:

- **DLSS Swapper archive** (on by default): archived DLSS, XeSS and FidelityFX DLLs. It
  is a mirror, not the publisher, is labelled as one, and each file is checked against
  the hashes its index publishes.
- **[OptiScaler-Extras](https://github.com/Agustinm28/OptiScaler-Extras)** (off for new
  installs; if you had it on, it stays on): community FSR 4 builds.
- **[FSR 4 shader overrides](https://github.com/zgauthier2000/fsr4-shader-performance-overrides)**
  (off by default): community builds made from AMD's FSR 4 DLL, checked against the
  SHA-256 GitHub publishes.

Community builds are third-party files, not AMD's, and the app names the source of each.
AMD driver files are optional and yours to supply: on Linux, import them under
*Settings → OptiScaler → AMD driver files*. On Windows your installed driver provides them.

#### What is never downloaded

A file its owner does not distribute on its own is never downloaded, bundled or linked.
AMD's FSR 4 driver files, `amdxcffx64.dll` and `amdvkffx64.dll`, ship only inside AMD's
driver package, so you bring them yourself. The DLSS, FSR and XeSS libraries that vendors
publish to ship inside games, and the AMD DLLs bundled in OptiScaler's releases, are
fetched for you when you ask.

### Updates

**Settings → General** says when a new version is out. Nothing is downloaded until you
press **Update to …**. On Linux and macOS the app replaces itself and restarts, so it
works in Steam Gaming Mode. On Windows it closes, updates and opens again. Your settings,
backups and downloads stay. The same page can also offer testing builds: they are not
recommended, may break, and are made for Linux x64 only.

You can also run the updater in the app's folder: `sh update.sh`, or on Windows
`powershell -ExecutionPolicy Bypass -File update.ps1`. It refuses a download that does not
match the size and checksum GitHub lists. On Windows the MCP server is in the `mcp`
folder ([details](docs/mcp.md#setup)).

### Command line

Run these in the app's folder (on Windows, `.\UpscalerManager.exe` in place of
`./UpscalerManager`). A game is an id from `scan` or part of its name.

```
./UpscalerManager scan
./UpscalerManager info <game>
./UpscalerManager health <game>
./UpscalerManager versions --channel beta
./UpscalerManager install <game>
./UpscalerManager remove <game>
./UpscalerManager swap <game> <dll> <version>
./UpscalerManager unswap <game> <dll>
./UpscalerManager --help
```

`install` shows what it will do and asks before it does it. `--help` lists every command,
option and exit code.

### Settings

Everything the app keeps is in one folder: `~/.config/UpscalerManager` on Linux and
macOS (or under `$XDG_CONFIG_HOME`), `%APPDATA%\UpscalerManager` on Windows. Settings are
in `config.json` there, as JSON. Most are changed in the app. To edit the file, close the
app first. Main options:

| Key | What it sets |
| --- | --- |
| `Theme`, `TextSize` | `system`, `light` or `dark`; `small`, `default` or `large` |
| `GamepadNavigation` | Whether a controller drives the app |
| `MenuShortcutKey` | The key that opens OptiScaler's own menu in a game |
| `Recipes`, `DefaultRecipe` | Saved install setups |
| `ScanSources` | Which launchers are scanned (only in the file), your game folders |
| `CheckAppUpdates`, `CheckComponentReleases`, `DownloadCoverArt`, `SwapRepositoryDownloads`, `SourceOptiScalerExtras`, `SourceFsr4ShaderOverrides` | The network switches (see below) |

The file layout is described in [docs/SPEC.md](docs/SPEC.md#files).

## Privacy

Upscaler Manager has no telemetry, no tracking and no account. Every request carries the
User-Agent `UpscalerManager/<version>` and nothing about you or your computer.

Network requests it can make:

| When | Where | Why | Switch (Settings, Network) |
| --- | --- | --- | --- |
| At startup and every 6 hours while open | api.github.com | Check for a new version of this app | `CheckAppUpdates` |
| At startup, and when a list is needed, at most every 15 minutes | api.github.com | List releases of OptiScaler, fakenvapi, OptiPatcher and other components | `CheckComponentReleases` |
| Only when you press install or update | github.com, objects.githubusercontent.com, release-assets.githubusercontent.com | Download a component or an app update | On request only |
| Index at startup and when you open a game; files when you press download | beeradmoore.github.io, dlss-swapper-downloads.beeradmoore.com | DLSS Swapper archive | `SwapRepositoryDownloads` |
| List with the component releases; a file when you install it | api.github.com, github.com, release-assets.githubusercontent.com | OptiScaler-Extras builds | `SourceOptiScalerExtras` |
| List when you open a game; a file when you install it | api.github.com, github.com, release-assets.githubusercontent.com | FSR 4 shader override builds | `SourceFsr4ShaderOverrides` |
| While the game list loads, once per game, again after 30 days | cdn.cloudflare.steamstatic.com | Cover art Steam has not stored on this computer | `DownloadCoverArt` |

Proxy settings, the optional GitHub token and other details are in
[docs/network.md](docs/network.md). Links you open yourself, such as the donation page,
open in your browser.

## Undoing changes

**A game.** On its page, choose **Remove OptiScaler** in the menu beside the main button.
For a swapped DLL, or FSR 4 added without OptiScaler, press **Undo** on its row. The
command line has `remove` and `unswap` (for a swapped DLL).

**The app.**

1. Remove the changes from your games, as above.
2. In the app's folder, run `./UpscalerManager uninstall-app`
   (Windows: `.\UpscalerManager.exe uninstall-app`). It removes the menu entry and icons
   on Linux and asks before deleting downloads, settings, logs and backups. It keeps
   backups that a game still depends on.
3. Delete the app's folder, and the Steam shortcut or MCP setting if you made one.
   Anything left is in the data folder named under [Settings](#settings), including a
   `Leftovers` folder of files the app set aside rather than delete.

### If a game breaks

1. Close the game. On its page, choose **Remove OptiScaler**, or **Undo** beside the DLL
   you swapped. Your original files go back.
2. If the main button says **Repair**, or you want to see what is wrong, use it or
   **Check health**.
3. Still broken? Have the launcher check the game's files. In Steam: **Properties →
   Installed Files → Verify integrity of game files**. In Heroic: **Verify and Repair**.

Do not delete the `Backups` folder in the app's data folder: it holds the only copy the
app has of your games' original files. Do not delete OptiScaler's files from a game folder
by hand while **Remove OptiScaler** works, because that does not put the originals back.

## Building from source

```bash
cargo build --release              # target/release/UpscalerManager and upscaler-mcp
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
native/omniloader/build.sh test    # the omniloader, tested under Wine
```

You need:

- Rust 1.95 or newer.
- On Linux, the development packages for fontconfig (fonts), xkbcommon (keyboard),
  Wayland (display) and udev.
- For the omniloader only: MinGW-w64 to build the Windows DLL, and Wine to test it. If
  `native/omniloader/out/omniloader.dll` exists when you build the app, it goes inside.

The Rust dependencies, each with its reason, are in
[docs/dependencies.md](docs/dependencies.md).

## Accessibility

- **Keyboard:** arrows move, Enter or Space activates, Escape or Backspace goes back, Tab
  and Shift+Tab step through controls, Page Up and Page Down (or `[` and `]`) change
  section, `x` installs, `y` plays, `v` changes view, `s` opens Settings, `,` and `.` step
  the filters. Home and End go to the first and last item.
- **Controller** (Linux): D-pad, A and B, bumpers for sections, triggers for filters, X to
  install, Y to play, View to change view, Menu for Settings.
- **Screen reader:** controls have names, roles and states for Linux and Windows screen
  readers, and results are announced. No screen reader has been tried with it yet.
- **Text and colour:** light and dark follow the system, or choose in Settings, with three
  text sizes. The app does not follow the system's high contrast mode. Together
  with the system's font size, text grows to at most twice its normal size.
- **Motion:** Settings, General has an Animations switch. On Windows the app also follows
  the system's setting; on Linux use the switch.

What has been checked, and what has not, is in
[docs/ACCESSIBILITY.md](docs/ACCESSIBILITY.md).

## Contributing

Issues and pull requests are welcome. Contributions are reviewed against the
[SOLXII principles](https://solxii.github.io/principles.html). How the app works is
described in [docs/SPEC.md](docs/SPEC.md), and how to work on it in
[docs/contributing.md](docs/contributing.md). [DESIGN.md](DESIGN.md) is the design
contract. Support is optional and unlocks nothing: see [DONATE.md](DONATE.md).

### Report a bug

In **Settings → About**, press **Open log folder** and attach `upscaler-manager.log` to a
[new issue](https://github.com/solxii/upscaler-manager/issues/new/choose). Read it first:
it holds folder paths, which usually include your user name. Replace what you do not want
to publish.

### How this project is built

This project is **heavily AI-assisted**. Most of the code was written by
[Claude](https://www.anthropic.com/claude) working from direction, review and hardware
testing by the maintainer. Stated plainly so you can judge for yourself:

- A release publishes only after the tests pass on Linux, Windows and macOS (Apple
  silicon), and the screenshots are rendered from the real window.
- Anything touching your game files goes through the backup-and-manifest layer.
- None of that makes it infallible. Bugs are the maintainer's responsibility: report them
  and they get fixed.

## Licence

Upscaler Manager is free software, released under the
[GNU General Public License v3.0 or later](LICENSE). It comes with no warranty.
Third-party notices are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

It is built on the work of others and keeps their attribution:

- The reused service layer comes from
  **[OptiScaler Client](https://github.com/Optiscaler-Client/Optiscaler-Client)**,
  originally by **[Agustín Montaña (Agustinm28)](https://github.com/Agustinm28)**. It was
  taken from a personal fork of that project, which has since been realigned with
  upstream and carries nothing of its own.
- The mod this app configures is **OptiScaler**, by the
  [upstream OptiScaler team](https://github.com/optiscaler/OptiScaler).
- The swapper's design and its download archive come from
  **[DLSS Swapper](https://github.com/beeradmoore/dlss-swapper)**, by
  **[Brad Moore (beeradmoore)](https://github.com/beeradmoore)** and its contributors,
  also GPL-3.0. No code was copied; what was taken is the swappable set, the
  hash-then-extract download discipline, and the archive of vendor builds this app links
  to and does not mirror. The years of collecting those builds are the part that could
  not be reimplemented.

The app was first written in C# with Avalonia and later rewritten in Rust. The rewrite
keeps your settings, backups and downloads.

---

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/wordmark-dark.svg">
    <img src="assets/wordmark-light.svg" alt="SOLXII" width="300">
  </picture>
</p>
