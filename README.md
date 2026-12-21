# VIse Manager

VIse Manager is a Windows desktop application for managing GTA VI mods across supported community runners, including Larp More Better, VODKA, VIctory and Darner.

The manager was developed primarily for `.dll` and `.asi` mods and also supports mods distributed in script folders. Its compatibility checks and installation rules were informed by an analysis of many mods listed on [LibertyCity](https://libertycity.net/), making it a useful choice for managing mods from that site. More complex mods, such as Homestead, may not be compatible. Community mods do not all follow the same structure or installation process, so please review each mod's instructions before installing.

The Windows executable is currently **not digitally signed**. Windows SmartScreen or antivirus software may display a warning for an unsigned or unfamiliar application, and some antivirus detections may be false positives. Treat each warning as a reason to verify the download and its source. You can also review the source code and build the application yourself.

Contributions are welcome. Feel free to open a pull request with improvements, compatibility fixes or support for additional mod layouts. Every pull request will be reviewed by the maintainer for correctness and potentially malicious changes before it is merged.

## Features

- Browse managed mods and detect files installed outside the manager.
- Preview package destinations, known dependencies and potential conflicts before importing.
- Import archives, folders and individual plugins or scripts.
- Enable and disable managed mods while checking for external changes.
- Download selected official dependencies with SHA-256 verification.
- Launch supported runners and review diagnostic information.
- Back up mods and loader configs as snapshots, compare a snapshot with the current state, and restore it with a pre-restore rollback.
- Detect whether an imported mod is made for VISE (`.asi` in `plugins/`, `.luau` in `scripts/`) or ViceHook (`.asi`/`.dll` in `mods/` next to `ViceHook.dll`, Lua mods in `mods/scripts/<mod>/`) from the README/installation text, the package layout, the ZIP name and the catalog entry; the install preview shows the clues, lets you switch the loader family, routes loose files to the matching folder and warns about files outside the conventional folder.
- Export the installed mod list as Markdown, JSON or plain text, and flag runtime files shared by more than one active mod.
- Suggest the install destination and loader (VISE or ViceHook) from the catalog entry (matched by the package's file names, no hash required) and from the author's instructions; the destination and loader controls always stay editable.

Compatibility depends on the mod, runner and game version. The built-in catalog identifies some packages by their exact hash. Other versions and unknown packages require review of the author's instructions. Console packages, save editors and external tools may require separate workflows.

The Dependencies menu offers a selection of pinned ViceHook and VISE releases, plus NMVI 0.2.0. Each download is checked against its pinned SHA-256 and shown in the installation preview. This list is included with the application and is not refreshed automatically. Check compatibility with your runner and mods before choosing a version.

## Build on Windows

Install the Rust toolchain using [rustup](https://rustup.rs/) and the Visual Studio C++ build tools. Windows `tar.exe` is used for archive handling.

```powershell
cargo build --release --locked
```

The executable is `target\release\VIse-Manager.exe`. The embedded catalog files in `src/` are required at build time. Existing settings remain at `%LOCALAPPDATA%\Vice Mods`.

## Usage

Open the application, select a supported runner installation and import a package. Check the preview and the author's requirements before installing. Close the game before changing managed files. Existing files and reserved destinations are protected against automatic overwrites.

## Tests

```powershell
cargo test --locked
```

Tests marked as ignored require local fixtures or network access. See the source for their requirements.

## Update notifications

The application checks the latest stable GitHub Release from this repository when it starts. To notify users about a new version, update the package version in `Cargo.toml`, build the executable and publish a stable GitHub Release with a matching tag such as `v0.3.3`. Drafts, prereleases and ordinary commits do not trigger the notification. The program opens the release page for the user and does not replace itself automatically. The optional Windows release archive can be named `VIse-Manager-win64.zip`.

## Project status

This project is under active development. Compatibility checks do not cover every mod or runtime combination. Confirm compatibility and keep backups of game data and user settings.

VIse Manager is an independent community project and is not affiliated with Rockstar Games or Take-Two Interactive.
