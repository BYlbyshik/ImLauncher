package ru.imlauncher.runtime.mixin;

import net.minecraft.client.player.AbstractClientPlayer;
import net.minecraft.client.resources.PlayerSkin;
import net.minecraft.resources.ResourceLocation;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;
import ru.imlauncher.runtime.LocalSkin;

@Mixin(value = AbstractClientPlayer.class, priority = 2100)
public abstract class AbstractClientPlayerMixin {
    @Inject(method = "getSkin", at = @At("RETURN"), cancellable = true, require = 1)
    private void imlauncher$overrideLocalSkin(CallbackInfoReturnable<PlayerSkin> cir) {
        AbstractClientPlayer self = (AbstractClientPlayer) (Object) this;
        if (!self.isLocalPlayer()) return;

        ResourceLocation texture = LocalSkin.texture();
        if (texture == null) return;

        PlayerSkin original = cir.getReturnValue();
        if (original == null) return;

        PlayerSkin.Model model = LocalSkin.slim() ? PlayerSkin.Model.SLIM : PlayerSkin.Model.WIDE;
        cir.setReturnValue(new PlayerSkin(
                texture,
                original.textureUrl(),
                original.capeTexture(),
                original.elytraTexture(),
                model,
                false
        ));
    }
}
