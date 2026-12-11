# Beta 20 validation

The Windows x64 release is built from the tagged source with the locked Rust dependencies.

- Eight client-options regression tests pass. Existing and imported Minecraft settings remain byte-for-byte unchanged.
- Three translated runtime-formatting tests pass.
- All six translated native catalogs include 1,054 strings; the five added runtime dictionaries cover 1,669 messages.
- The first-run probe exercises all seven languages, nickname validation, back navigation, presets, custom slider persistence and reopening setup.
- A real Sodium 1.21.8 file is recognized by SHA-512 through Modrinth. Its pinned version ID, project name and embedded icon are verified.
- Two disposable localhost ImLink services exercise invitation delivery, rejection before acceptance, invalid tokens, decline, cancellation, resumption at 131,072 bytes, complete-archive SHA-512 and fresh-instance import.
- Mixed packages send offline files while delegating only pinned online files to the download function.
- Corrupt archive bytes are rejected without leaving an imported instance.
- A simulated MultiServer commit failure restores the original affected files.
- A deliberately blocked picker worker leaves the UI mutable; the callback returns in under one millisecond on the test PC.
- Native screenshots are reviewed at 1,100×680 and 1,440×860, including the corrected performance tabs and server-card spacing.
- A read-only probe confirms that the existing library metadata remains unchanged.

LAN/VPN routing has not been tested end-to-end through another physical PC’s Radmin/Tailscale network. The automated services use loopback; a real two-PC session is still needed to validate a particular VPN/firewall configuration. The picker probe tests UI isolation with an injected worker, rather than automatically choosing a folder in the Windows shell dialog.
