# Portable modpacks and LAN sharing

Use an instance’s **••• → Export .impack** action to create one portable file. Import it from **Import → Import .impack** and review the contents before installing.

The package records the exact Minecraft version, loader and loader version, file paths, file sizes and SHA-512 hashes. Modrinth files use pinned project/version IDs and exact download URLs. Resource-pack order, selected shader, disabled mod filenames and shareable mod configuration are preserved.

The preview shows Modrinth projects first, with their name, version and embedded thumbnail when available. Other files appear afterwards with their complete relative filename. The list is virtualized so large packs do not create thousands of widgets at once.

## What travels

- Files recognized on Modrinth download directly from Modrinth at the receiving PC.
- Files unavailable in the catalog are inside the .impack ZIP.
- Small shareable configuration files may be embedded in the manifest.
- If catalog recognition is unavailable, the source files stay embedded instead of guessing newer versions.

Worlds, screenshots, accounts, credentials, personal client options and managed skin hooks are excluded. Configuration files with recognizable secrets and private locations are filtered. Review custom configuration before distributing a pack publicly.

## LAN / VPN exchange

Choose **••• → Send to a friend**, review the pack, select an online confirmed friend and send the invitation. The receiver reviews the same contents and explicitly accepts or declines. Accepting creates a **new instance**; it does not overwrite the receiver’s existing pack.

The launcher sends only the .impack container over LAN. Modrinth files download separately. An interrupted container transfer resumes from its saved part, and the complete archive is checked with SHA-512 before import. Import checks every individual file again. You can cancel preparation, receiving or import.

Both clients need Beta 20 or newer for this exchange. ImLink must be enabled and the chosen route must be reachable through the LAN/VPN firewall. It is a direct trusted-network protocol, not a public internet relay or encrypted file-hosting service.

A transfer grant is targeted to one peer address and profile, uses a random capability token, expires after 30 minutes and is revoked after completion, decline or sender cancellation. At most four transfer connections run concurrently.

## Legacy links

Beta 19 text recipes can still be selected as a file. If they refer to external offline content, choose the sender’s matching ZIP before importing. New exports produce a single .impack archive.
