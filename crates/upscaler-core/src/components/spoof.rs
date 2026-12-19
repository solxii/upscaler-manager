// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Replaces Components/SpoofMethod.cs.

/// What the install writes for the "Nvidia override" - the lie that unlocks a DLSS
/// option a game hides from AMD and Intel. `Off` is the app's default: nothing but a
/// hidden DLSS option needs it, and some games crash with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpoofMethod {
    /// Write `[Spoofing] Dxgi=false`. Costs nothing but a DLSS option the game gates on
    /// the vendor.
    #[default]
    Off,
    /// Write `[Spoofing] Dxgi=true` - the game is told it has an RTX 4090.
    On,
    /// Leave `[Spoofing] Dxgi=auto`: on for AMD and Intel, off for Nvidia, minus the
    /// games OptiScaler's own quirk table knows it breaks.
    Auto,
    /// Install `plugins/OptiPatcher.asi` and force `[Plugins] LoadAsiPlugins=true`,
    /// patching the game's vendor checks in memory. Dxgi stays at auto.
    OptiPatcher,
}
