# Portable modpacks and LAN sharing

Use an instance’s **••• → Export .impack** action to create one portable file, named after the instance and its Minecraft version. A pack named **Survival** on 1.21.1 produces **Survival - 1.21.1.impack**. The manifest is inside the file. Import it from **Import → Import .impack** and review the contents before installing.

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

For the most reliable transfer, run **Beta 24 or newer on both computers**. Enable ImLink and use a trusted LAN or VPN. ImLink checks the saved profile and tries the advertised friendship port. The same TCP connection can carry the invitation, response, file and confirmation, even when the recipient cannot connect back to the sender. If it drops, the sender can reconnect to the same invitation. Older clients (Beta 20–23) require the dedicated exchange port to be reachable in both directions.

Leave the transfer window open until the friend accepts or declines. **Cancel** revokes the transfer. If the connection remains unavailable, send the single exported .impack by another route. The recipient can preview it in **Import**.

A transfer grant targets a peer address and profile, uses a random capability token and expires after 30 minutes of inactivity. Completion, decline and sender cancellation end the grant. Use a trusted network because ImLink does not provide transport encryption.

## Legacy links

Beta 19 text recipes can still be selected as a file. If they refer to external offline content, choose the sender’s matching ZIP before importing. New exports produce a single .impack archive.
