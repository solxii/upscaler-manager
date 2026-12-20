// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
//! Swapping a game's own upscaler files for other builds, and putting them back.
//! Replaces Services/DllSwapService.cs and Services/Fsr4SwapService.cs.

pub mod dll;
pub mod fsr4;

#[cfg(test)]
pub(crate) mod fixtures;
