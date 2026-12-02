# Licensing notes

The original ImLauncher application source is offered under the MIT license in `LICENSE`.

Slint 1.18.1 declares `GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0`. This repository does not claim a commercial Slint license. The combined native build artifacts produced here use the GPL-3.0-only option; a copy of that license is provided in `COPYING`. The original MIT notices remain applicable to the ImLauncher source files.

Corresponding application source and build scripts are in this repository. `Cargo.lock` identifies the exact dependency releases, checksums, and source registries needed to reproduce a build. Slint's source is available at https://github.com/slint-ui/slint/tree/v1.18.1 and through the `slint` crate release on crates.io. The sources of the other Rust dependencies are identified in `Cargo.lock` and can be retrieved with `cargo fetch --locked`.

The small bundled NeoForge local-skin adapter is built from the source in `runtime-adapters/neoforge-1.21.1`. Third-party standalone skin mods are downloaded separately; see `THIRD_PARTY_NOTICES.txt`.

Minecraft game files, Java distributions, personal modpacks, saved worlds, and private server plugins are not included in this repository.
