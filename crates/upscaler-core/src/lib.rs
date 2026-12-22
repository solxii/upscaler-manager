// Upscaler Manager - GPL-3.0-or-later. See repository LICENSE.
// Copyright (C) 2026 filobus97
// Based on OptiScaler Client (Copyright (C) 2026 Agustín Montaña / Agustinm28).
//
// The core of Upscaler Manager: everything except the window. Module docs name the C# files
// (before v0.37.0) each one replaced.

pub mod analyze;
pub mod archive;
pub mod backup;
pub mod components;
pub mod config;
pub mod desktop;
pub mod exclusions;
mod fsutil;
pub mod gpu;
pub mod hash;
pub mod ini;
pub mod input;
pub mod install;
pub mod log;
pub mod logfile;
pub mod manage;
pub mod models;
pub mod net;
pub mod paths;
pub mod pe;
pub mod profiles;
pub mod scan;
pub mod session;
pub mod storage;
pub mod swap;
