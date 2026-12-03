# Changelog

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
