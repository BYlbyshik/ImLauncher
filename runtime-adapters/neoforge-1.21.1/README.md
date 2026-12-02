# Historical local-only adapter

This adapter is retained as reference for 0.1.x. The 0.2 launcher uses the separate CustomSkinLoader Universal client component and a local per-player CustomSkinAPI provider instead. This old adapter is removed from managed instances when the new component is prepared, to avoid competing skin hooks.

# ImLauncher Runtime — NeoForge 1.21.1

Internal client-only skin bridge used automatically by ImLauncher. Users never
install or manage this JAR manually. The launcher embeds the prebuilt JAR from
`assets/runtime-adapters/` and writes it to an instance only for NeoForge 1.21.1
when a local skin is selected.

The runtime only overrides `AbstractClientPlayer#getSkin()` for the local player,
loads the PNG path supplied via JVM properties, registers it as a normal Minecraft
texture, and preserves the vanilla rendering pipeline (including the second skin
layer and Steve/Alex geometry).

Rebuild with Java 21 and Gradle:

    gradle clean jar

After rebuilding, copy the resulting JAR to:

    assets/runtime-adapters/imlauncher-runtime-neoforge-1.21.1.jar
