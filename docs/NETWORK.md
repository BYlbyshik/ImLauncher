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

### Local service ports

| Service | Port |
| --- | --- |
| Discovery | UDP 48888 |
| Legacy pack sync | TCP 48889 |
| World sharing | TCP 48890 |
| Friendship, chat and two-way .impack exchange (Beta 24+) | TCP 48891 |
| MultiServer | TCP 48892 |
| Cosmetics | TCP 48893 |
| Dedicated .impack exchange for older clients and fallback | TCP 48894 |

TCP services may select fallback ports at preferred + 16*n for n=0..8; the actual service port is advertised to peers. The new pack exchange can also use an available ephemeral port if all preferred slots are occupied. Discovery retains the fixed UDP port.

On Beta 24 and later the sender can use the recipient’s advertised friendship port for the whole .impack exchange. The receiver can answer and download over the same connection. ImLink checks profiles when selecting alternate routes. An unverified discovery broadcast cannot change a saved friend’s address.

The .impack exchange sends unavailable files across the friend’s route and downloads catalog files directly from Modrinth. See [sharing](SHARING.md) for confirmation and integrity checks.
