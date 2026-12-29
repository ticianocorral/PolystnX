//! Shared bits for the `polystnx-app` binaries.
//!
//! - [`config`] — `polystnx.cfg` (run-ahead, fullscreen, key binds).
//! - [`core_update`] — download/update the PCSX Rearmed core from the libretro buildbot.
//! - [`dirs`] — the portable app layout (one root: next to the executable
//!   on Windows/Linux, `~/Documents/PSX PolystnX` on macOS).
//! - [`devmenu`] — the dev-mode menu (Konami-code secret; blank for now).
//! - [`idle`] — the idle/root screen (`polystnx`'s home: TV off, "Inserir cartucho").
//! - [`poly`] — the one-file-per-game container (`.poly`): art, playback, packing.
//! - [`rom_rename`] — rename ROMs to their canonical No-Intro name (settings-screen action).
//! - [`runner`] — the emulator run-loop (`emu-run`, and `polystnx` between games).
//! - [`settings`] — the settings screen (`polystnx` only, opened with `O` on the shelf).
//! - [`sfx`] — the console's embedded foley sounds (power/CD seek).
//! - [`shelf`] — the selector grid (`selector`, and `polystnx` between games).
//! - [`update_check`] — startup checks for a newer release/PCSX Rearmed core.

use polystnx_platform::{Cabinet, Picture, TvSound};

pub mod album;
pub mod bios;
pub mod cheater_fish;
pub mod config;
pub mod console_art;
mod controls_screen;
pub mod core_update;
pub mod dat_update;
pub mod devmenu;
pub mod dirs;
pub mod generic_disc;
pub mod idle;
pub mod imgutil;
pub mod logo;
pub mod manual;
pub mod memcard;
pub mod night_pick;
pub mod poly;
pub mod psx_gpu;
pub mod rom_rename;
pub mod runner;
pub mod settings;
pub mod sfx;
pub mod shelf;
mod shelf_furniture;
mod shelf_nav;
mod shelf_view;
pub mod update_check;

/// Passa para o gabinete tudo o que a configuração diz da TV: na abertura e
/// a cada mudança nas configurações.
pub fn apply_tv_settings(cfg: &config::Config, cab: &mut Cabinet) {
    cab.set_volume(cfg.tv_volume);
    cab.set_composite(cfg.av_composto);
    let [brilho, contraste, cor, nitidez] = cfg.tv_picture;
    cab.set_picture(Picture {
        brilho,
        contraste,
        cor,
        nitidez,
    });
    cab.set_tv_sound(if cfg.tv_speaker {
        TvSound::Speaker
    } else {
        TvSound::Stereo
    });
    cab.set_flyback(cfg.flyback_whine);
    cab.set_burn_in(cfg.burn_in);
}

/// O "H" do HowLongToBeat (o favicon do site, embutida) — a estante registra
/// no `Cabinet` para o cabeçalho do bloco de tempos
/// (as barras "zerar / + extras / 100% / todos" da aba informações).
pub const HLTB_ICON_PNG: &[u8] = include_bytes!("../assets/hltb-icon.png");

/// A logo da IGDB (o quadrado roxo do press kit, embutida) — a estante
/// registra no `Cabinet` para o cabeçalho da seção de nota.
pub const IGDB_ICON_PNG: &[u8] = include_bytes!("../assets/igdb-icon.png");
