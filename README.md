<div align="center">
  <img src="assets/imlauncher.png" alt="ImLauncher emerald I/M icon" width="88" />
  <img src="docs/images/hero.svg" alt="ImLauncher — native Minecraft launcher and modpack manager" width="100%" />

  [![Windows build](https://github.com/BYlbyshik/ImLauncher/actions/workflows/windows.yml/badge.svg)](https://github.com/BYlbyshik/ImLauncher/actions/workflows/windows.yml)
  ![Rust](https://img.shields.io/badge/Rust-2024%20edition-dea584?logo=rust&logoColor=white)
  ![UI](https://img.shields.io/badge/Native%20UI-Slint-63d6b3)
  ![Status](https://img.shields.io/badge/Status-Beta-f0b45d)

  **A native Minecraft launcher for building, organizing, and playing your modpacks.**

  [Download](https://github.com/BYlbyshik/ImLauncher/releases) · [Features](#features) · [Settings behavior](#settings-behavior) · [Build](#build-from-source) · [Contributing](CONTRIBUTING.md)
</div>

## Download

**[Android 0.3.1 Beta · APK](https://github.com/BYlbyshik/ImLauncher/releases/download/android-v0.3.1/ImLauncher-Android-0.3.1-beta.apk)** · [Android guide and source](android/README.md)

ImLauncher for Android 8 and later lets you choose a Minecraft PE version, review the package size and start a download from MCPEHub. Android asks before installing. Browse add-ons, textures and maps from the same catalog. Minecraft is not included. MCPEHub is a third-party source and its APKs may be modified. This Android beta uses a test signing certificate.

**Already using Android 0.3.0?** Install 0.3.1 over your current copy once. Future Android releases are checked on launch and downloaded automatically on unmetered connections. Open **Профиль → Автообновления** to change this or check manually. Android asks before applying the update.

<p align="center">
  <img src="android/screenshots/home.png" alt="Android home" width="26%"/>
  <img src="android/screenshots/version.png" alt="PE version selection" width="26%"/>
  <img src="android/screenshots/installed.png" alt="Installation confirmation" width="26%"/>
</p>

**[Download ImLauncher Beta 26 for Windows x64](https://github.com/BYlbyshik/ImLauncher/releases/download/v0.2.0-beta.26/ImLauncher-0.2.0-beta.26-Windows-x64.zip)** · [All releases](https://github.com/BYlbyshik/ImLauncher/releases)

Extract the ZIP and run the included `.exe`. Close any running launcher, including its tray icon, before replacing an older copy. Your existing library remains in the launcher data folder.

Starting with Beta 21, the Windows x64 launcher can check GitHub Releases and download updates in the background. Open **Settings → About & updates** to check manually or restart and apply a downloaded update. You can turn off automatic checks there.

To publish an update, create a release with a tag matching the version in Cargo.toml, such as v0.2.0-beta.26. Attach ImLauncher-0.2.0-beta.26-Windows-x64.zip with ImLauncher.exe at its root. The updater uses the SHA-256 digest reported by GitHub for the uploaded asset. Mark beta releases as prereleases.

## Features

| Area | What you can do |
| --- | --- |
| **Instance library** | Pick a pack in Panorama, launch it with Play, or open All instances to search, filter and import. Choose a custom cover or use one of eight bundled scenes. |
| **Mods & content** | Browse Modrinth and optional CurseForge results. Install specific releases, search installed mods and identify files by hash. |
| **Loaders & runtime** | Prepare Minecraft and Java, manage Fabric / Forge / NeoForge / Quilt profiles, and update a pack's loader. |
| **Imports & sharing** | Discover common launcher installations, import existing packs, and preview and share .impack files with pinned versions and embedded offline files. |
| **Friends & servers** | Use accepted LAN/VPN pack transfers with resumed downloads, chat, local servers, saved addresses and shared worlds. |
| **Personalization** | Choose themes, colors, backgrounds, card styles, and profile decorations; use the skin editor and screenshot gallery. |
| **Diagnostics** | Inspect launch errors and test the services the launcher needs, including supported fallback routes. |
| **Optional extras** | Try the built-in arcade and cosmetic progression, or unlock the cosmetic collection in settings. |

Windows is the primary target. The launcher supports Belarusian, Ukrainian, French, German, Italian, Russian, and English. Original third-party content and game logs use their source language. Some longer translated technical messages may benefit from native-language proofreading. Features are under active development, especially networking and loader-specific cosmetics.

## First launch

Choose your language, confirm your local Minecraft nickname, then pick a performance preset or adjust memory, render distance, simulation and FPS using the custom sliders. If you already use ImLauncher, the wizard starts with your existing profile and offers **Keep current settings**. Finish the wizard to save your choices. You can reopen it from Settings.

## Screenshots

**Panorama in Beta 26** · [Full gallery and comparison with Beta 20](docs/screenshots/beta26/README.md)

![Panorama home and instance switcher](docs/screenshots/beta26/library.png)

| Installed mods and catalog | Friends and LAN |
| --- | --- |
| [![Instance editor](docs/screenshots/beta26/mods.png)](docs/screenshots/beta26/mods.png) | [![Friends and LAN](docs/screenshots/beta26/friends.png)](docs/screenshots/beta26/friends.png) |

These native Slint screenshots use a sample profile, a mock mod catalog and a demonstration conversation.

Read about [portable packs and LAN sharing](docs/SHARING.md) and [server management and recovery](docs/MULTISERVER.md).

## Settings behavior

**Launcher graphics presets are starting defaults, not a reset on every launch.**

- A new instance without `options.txt` receives the launcher's graphics defaults once.
- Existing `options.txt` files are left untouched, including files imported from another launcher.
- Changes made in Minecraft — such as render distance, simulation distance, FPS limits, and key bindings — survive subsequent launches.
- Changing a launcher graphics preset does not silently reset an existing instance.
- JVM settings, memory limits, Java selection, and other launch-time options continue to follow the selected launcher or per-instance launch profile.

The initial options file is written completely before it is published. Concurrent initialization cannot replace a file another process has just created.

## Build from source

### Requirements

- A recent stable **Rust** toolchain, using the MSVC target on Windows.
- **Visual Studio Build Tools** with C++ tools and a Windows SDK.
- A graphics driver supported by Slint's native renderer.

Minecraft's Java runtime is separate from the launcher build. The launcher can prepare a suitable runtime, or you can select an existing Java installation.

```powershell
git clone https://github.com/BYlbyshik/ImLauncher.git
cd ImLauncher
cargo build --release --locked
.\target\release\imlauncher.exe
```

You can also use `scripts/build_windows.ps1`. The [Windows workflow](https://github.com/BYlbyshik/ImLauncher/actions/workflows/windows.yml) runs settings, localization, setup, LAN transfer and recovery checks and produces a Windows build artifact.

### Run the focused regression tests

These compile the actual client-options initializer without bringing up the launcher UI:

```powershell
cargo test --locked --manifest-path tests/client_options/Cargo.toml
```

The tests cover first-run defaults, player edits, imported settings, preset changes, concurrent initialization, shader settings, empty files, and invalid paths.

## Local data

By default, Windows data is stored in:

```text
%LOCALAPPDATA%\ImLauncher
```

Each instance has its own game directory. `IMLAUNCHER_DATA_DIR` can select a separate data folder for development or testing. Personal profiles, worlds, local logs, settings backups, and generated test data are excluded from this repository.

Offline player profiles are supported. Individual servers can require their own authentication.

## Networking

The launcher uses Modrinth, Minecraft's runtime services, loader metadata, and Java distribution endpoints. Supported NeoForge and Minecraft downloads have fallback routes through BMCLAPI. Downloads support retries and validated resumption; completed files are checked against available metadata.

### Modrinth and CurseForge

The mod catalog includes popular projects and search results from both sources after CurseForge is connected. In **Settings → Downloads & network**, choose the preferred source and save the settings. Projects with matching slugs and authors share a card, and unique projects from either source remain available. Client-only and server-only filters use Modrinth because CurseForge does not expose equivalent side metadata.

To connect CurseForge:

1. Open **Settings → Downloads & network → Preferred mod source** and click **How to get a key**. Follow the [official CurseForge guide](https://support.curseforge.com/support/solutions/articles/9000208346-about-the-curseforge-api-and-how-to-apply-for-a-key) to request developer access for your integration.
2. After Overwolf approves the request, use the Core API key associated with your approved access. See the [API authentication documentation](https://docs.curseforge.com/rest-api/#authentication) for the developer console.
3. In ImLauncher, paste the key into **CurseForge API key**, click **Save key**, then reopen the mod search. The launcher checks access before saving. Use **Check key** to verify a saved key or **Remove key** to remove it.

Windows stores the key in Credential Manager. Developers can also set the CURSEFORGE_API_KEY environment variable as a fallback when a Windows credential is absent. Modrinth is available before setup. Files and required dependencies use the official API and CDN. Projects that restrict third-party distribution link to their page.

### Orbit widget

Open ImLauncher Beta 21 once. In [Orbit](https://github.com/BYlbyshik/orbit-launcher), add the ImLauncher widget and choose a pack or server. Link a client pack in the server settings to make it available for joining. For Minecraft versions with Quick Play, ImLauncher connects automatically. Older versions get a saved server entry in Multiplayer.

Network diagnostics have a one-minute overall budget and report hosts that do not answer in time. The optional zapret integration updates domain lists in a folder you select; it does not install a system service.

See [network services](docs/NETWORK.md) for the fixed endpoints and mirror behavior.

## Project layout

```text
src/                 Launcher, content, runtime, networking, and diagnostics
ui/                  Slint views and theme components
assets/              Artwork, icons, sounds, and the local skin adapter
runtime-adapters/    Source for the bundled local skin adapter
tests/client_options/ Lightweight regression-test harness
```

## Contributing

Bug reports should include the launcher version, Minecraft version, loader, reproduction steps, and a redacted log excerpt. Please remove access tokens, private addresses, and personal paths before posting logs. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Original ImLauncher source is licensed under [MIT](LICENSE). Third-party components retain their own licenses. Native builds use Slint; see [licensing notes](docs/LICENSING.md), [COPYING](COPYING), and [third-party notices](THIRD_PARTY_NOTICES.txt).

---

<sub>If you ever feel like buying me a cookie, a small BTC tip is always appreciated.</sub><br>
<sub>BTC: <code>bc1qm43lfll2fm088jhnnaa37p48zxxc5dvuakzteu</code></sub>


---

## 🥔 [Bulba Launcher](https://github.com/BYlbyshik/Bulba-Launcher)

**[Download for Windows](https://github.com/BYlbyshik/Bulba-Launcher/releases/latest/download/Bulba-Launcher.exe) · [Download for Android](https://github.com/BYlbyshik/Bulba-Launcher/releases/latest/download/Bulba-Launcher.apk)**

Browse, install and update BYlbyshik apps from one catalog. Each app also remains available on its own release page.
