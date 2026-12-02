package ru.imlauncher.runtime;

import com.mojang.blaze3d.platform.NativeImage;
import net.minecraft.client.Minecraft;
import net.minecraft.client.renderer.texture.DynamicTexture;
import net.minecraft.resources.ResourceLocation;

import java.io.InputStream;
import java.nio.file.Files;
import java.nio.file.Path;

public final class LocalSkin {
    private static final ResourceLocation TEXTURE_ID = ResourceLocation.fromNamespaceAndPath("imlauncher", "profile/local_skin");
    private static volatile boolean initialized;
    private static volatile boolean failed;

    private LocalSkin() {}

    public static ResourceLocation texture() {
        if (initialized) return TEXTURE_ID;
        if (failed) return null;
        synchronized (LocalSkin.class) {
            if (initialized) return TEXTURE_ID;
            if (failed) return null;
            try {
                String raw = System.getProperty("imlauncher.skin.path", "").trim();
                if (raw.isEmpty()) {
                    failed = true;
                    return null;
                }
                Path path = Path.of(raw);
                if (!Files.isRegularFile(path)) {
                    failed = true;
                    return null;
                }
                try (InputStream in = Files.newInputStream(path)) {
                    NativeImage image = NativeImage.read(in);
                    if (image.getWidth() != 64 || image.getHeight() != 64) {
                        image.close();
                        failed = true;
                        return null;
                    }
                    DynamicTexture texture = new DynamicTexture(image);
                    Minecraft.getInstance().getTextureManager().register(TEXTURE_ID, texture);
                }
                initialized = true;
                return TEXTURE_ID;
            } catch (Throwable error) {
                // A lookup can happen before the renderer is fully ready. Keep
                // transient registration failures retryable instead of permanently
                // falling back to the default skin for the whole session.
                System.err.println("[ImLauncher Runtime] Local skin registration failed: " + error);
                return null;
            }
        }
    }

    public static boolean slim() {
        return "slim".equalsIgnoreCase(System.getProperty("imlauncher.skin.model", "wide"));
    }
}
