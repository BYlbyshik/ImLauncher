# Changelog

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
