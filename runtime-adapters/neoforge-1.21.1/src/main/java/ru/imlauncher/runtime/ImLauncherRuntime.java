package ru.imlauncher.runtime;

import net.neoforged.fml.common.Mod;

@Mod(ImLauncherRuntime.MOD_ID)
public final class ImLauncherRuntime {
    public static final String MOD_ID = "imlauncher_runtime";

    public ImLauncherRuntime() {
        // Client-side skin hook is installed through Mixin. No gameplay content.
    }
}
