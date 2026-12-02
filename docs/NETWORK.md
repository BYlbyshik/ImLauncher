# Network services

Fixed HTTPS services used by the launcher include:

| Purpose | Hosts |
| --- | --- |
| Modrinth content | `api.modrinth.com`, `cdn.modrinth.com` |
| Minecraft metadata and files | `piston-meta.mojang.com`, `piston-data.mojang.com`, `libraries.minecraft.net`, `resources.download.minecraft.net` |
| Fabric | `meta.fabricmc.net`, `maven.fabricmc.net` |
| Forge | `maven.minecraftforge.net`, `files.minecraftforge.net` |
| NeoForge | `maven.neoforged.net` |
| Quilt | `meta.quiltmc.org`, `maven.quiltmc.org` |
| Java downloads | `api.adoptium.net`, `github.com`, `release-assets.githubusercontent.com` |
| Skins | `laby.net`, `api.mojang.com`, `sessionserver.mojang.com`, `textures.minecraft.net` |
| Server runtimes | `fill.papermc.io`, `fill-data.papermc.io`, `api.purpurmc.org` |
| ImCraft integration | `imcraft.ru`, `map.imcraft.ru` |
| Supported fallback downloads | `bmclapi2.bangbang93.com` |

BMCLAPI redirects downloads to distributed nodes. Observed nodes include `open-bmcl-api.lunar.cc`, `bmclapi3.mcsw.io`, `mirrors.qlu.edu.cn`, and `mirrors.cernet.edu.cn`; that list is not permanent.

Minecraft manifests, imported profiles, modpack manifests, custom provider configuration, project descriptions, and redirects can introduce other hosts. CDN IP addresses are not pinned.

## Download checks

Known download endpoints can use supported mirrors. Libraries and files with authoritative hashes are checked against them. NeoForge installers also undergo archive integrity and requested-version checks. When an official installer checksum endpoint is unavailable, the supported installer fallback relies on HTTPS plus archive/version validation; it is not an independent publisher-signature check.

Partial downloads resume only when server validators and returned ranges permit it. Otherwise they restart. Failed or incomplete transfers do not replace the completed destination.

## Local networking

LAN/VPN functions use local TCP/UDP services for discovery, chat, skins, packs, worlds, and managed servers. Availability depends on routing and local firewall rules. These features remain experimental.
