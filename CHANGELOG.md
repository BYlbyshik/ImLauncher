# Changelog

## 0.2.0-beta.26

- Extend Panorama across the catalog, instance editor, friends, servers, profiles, settings, screenshots, import and instance creation.
- Group workspace actions, add section icons and instance artwork, and make the server controls scroll on compact displays.
- Give incoming and outgoing messages separate bubbles and streamline profile actions. Refresh translations for six languages.

## 0.2.0-beta.25

- Introduce Panorama, a full-window home with a quick launch button, a strip of selectable instances and eight bundled scenes. Personal covers take priority and the last successfully started instance is remembered.
- Keep search, filters, import and alternate library layouts under All instances. The top bar offers direct access to the catalog, friends and profile. Servers, ImCraft, screenshots and Studio are in the overflow menu.
- Show the installed loader version on each card. Decode full covers on a background worker with a bounded cache and discard stale results during rapid changes.

## 0.2.0-beta.24

- Export one named .impack per modpack. Keep the manifest, pinned Modrinth downloads and offline files together. Existing legacy links are still readable.
- Exchange packs in both directions over one ImLink connection when both clients support it. Retry interrupted offers without duplicate prompts and preserve explicit consent and checksum checks.
- Handle fragmented requests on Windows, refresh friend routes across VPN adapters, and show transfer progress and specific connection errors.
- Improve chat delivery, world transfers, skin synchronization and shared pack updates. Use the actual build version in the window title.

## 0.2.0-beta.23

- Recover the exact loader version from instance logs or profiles when exporting an automatic instance. Include it in .impack and LAN previews.
- Check CurseForge catalog access before saving a new key, and add an in-app check for a saved key.
- Report HTTP 401, 403 and 429 separately. Prefer the key saved in Windows Credential Manager over the development environment variable.

## 0.2.0-beta.22

- Search Modrinth and CurseForge in one mod catalog, with source labels and a configurable preference for matching projects.
- Browse and install compatible CurseForge releases and required dependencies using the official API. Store the API key in Windows Credential Manager and follow the setup guide from Settings.

## 0.2.0-beta.21

- Add the Orbit widget integration for launching a pack, joining a linked server, or starting a local server.
- Install resource packs and shaders while Minecraft is open without reloading the instance or losing catalog position.
- Edit the mod install queue in the background and update the affected catalog row in place.
- Keep Modrinth transfer retries bounded while preserving validated resumption and checksum verification.
- Fix compilation of the mod description and host-list support examples after localization.
- Add background checks and downloads from GitHub Releases on Windows x64, with a manual restart to apply the update.
- Reorganize Settings, add the Slate palette and reduce navigation transition delays.
- Add the developer's GitHub profile and support address to About & updates, translated into all supported languages.

## 0.2.0-beta.20 — 2026-12-11

- Replace new link exports with a single .impack file containing a locked download recipe and unavailable offline files.
- Preview Modrinth projects with names, versions and embedded artwork, followed by custom files with full filenames. Pin every content file by SHA-512.
- Add accepted friend-to-friend pack transfers over LAN/VPN, cancellation, resumed container transfers and individual file verification. Catalog files download directly from Modrinth.
- Redesign the instance actions menu, remove coarse card trims, add Cinema and Mosaic library layouts, and space out the cosmetic store.
- Add appearance reset while retaining purchases and progression.
- Add higher first-run performance presets and custom RAM, render, simulation and FPS sliders.
- Isolate Windows file/folder pickers from the launcher UI, including zapret, backgrounds and covers.
- Add server-library filters, improve small-window controls, limit MultiServer connections and retry interrupted world files.
- Retain previous changed world files and roll back failed application; prepare server mod replacements before swapping directories.
- Improve discovery route deduplication and peer retention; clear stopped server runtime status.
- Refresh the Windows icon and keep the new controls translated in all seven supported languages.

## 0.2.0-beta.19 — 2026-12-03

- Added Belarusian, Ukrainian, French, German, and Italian across launcher menus, setup, status messages, imports, skins, servers, and diagnostics.
- Keep progress tracking and automatic network diagnostics working when runtime messages are translated.
- Choose one of seven languages on first launch or reopen setup from Settings. The launcher remembers the selection.

## 0.2.0-beta.18 — 2026-12-02

- Choose a language, a local Minecraft nickname, and a performance profile in a three-step setup wizard.
- Align button fills with their themed outlines and smooth the hover, press, and release feedback in the library, sidebar, and setup wizard.
- Select English or Russian for launcher menus and switch later by reopening setup in Settings.
- Existing players can keep their profile and their current settings. The memory presets take installed RAM into account.

## 0.2.0-beta.17 — 2026-12-02

### Fixed

- Keep player-owned Minecraft settings across launches. Graphics defaults are now seeded only when an instance has no `options.txt`.
- Preserve existing and imported settings during migration from earlier launcher versions.
- Publish first-run defaults without overwriting a file created concurrently.
- Initialize graphics before local skin preparation creates resource-pack settings.

### Added

- Eight focused regression tests for client-options initialization.
- English project documentation and a Windows build workflow.

## Earlier development

The existing native launcher includes the instance library, Modrinth content management, launcher imports, skins, themes, local networking, and loader/runtime preparation. Beta 16 added additional themes and improved NeoForge fallback downloads and network diagnostics.
