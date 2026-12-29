//! As telas de menu usadas de verdade, com cliques e teclas agendados: a
//! sugestão da noite, a tela de controles e a troca de língua. Roda numa
//! pasta de dados temporária e não toca nos arquivos do jogador.
//!
//! `cargo run -p polystnx-app --example menu_click -- <jogo.chd>`

use std::time::Duration;

use polystnx_app::config::Config;
use polystnx_app::shelf::{self, Pick, ShelfOpts};
use polystnx_app::{dirs, settings};
use polystnx_domain::Catalog;
use polystnx_platform::tr::{lang, Lang};
use polystnx_platform::{PadButton, Platform};

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(e.to_string())
}

fn main() -> anyhow::Result<()> {
    let chd = std::env::args().nth(1).ok_or_else(|| err("falta o .chd"))?;
    let home = std::env::temp_dir().join(format!("polystnx-clique-{}", std::process::id()));
    std::fs::create_dir_all(&home)?;
    std::env::set_var("HOME", &home);
    std::env::remove_var("XDG_DATA_HOME");
    for d in [dirs::roms_dir(), dirs::config_dir()] {
        std::fs::create_dir_all(d)?;
    }
    std::fs::copy(chd, dirs::roms_dir().join("Jogo.chd"))?;

    let mut plat = Platform::new().map_err(err)?;
    let mut cab = plat
        .create_cabinet("PolystnX", 1280, 800, false)
        .map_err(err)?;
    let ms = Duration::from_millis;

    // "sugestão", "outra" e "jogar".
    let catalog = Catalog::open(&dirs::roms_dir(), &dirs::library_path()).map_err(err)?;
    let opts = ShelfOpts {
        max_frames: Some(240),
        night_pick: true,
        ..Default::default()
    };
    for (i, (x, y)) in [(338, 109), (575, 511), (430, 511)].into_iter().enumerate() {
        plat.push_synthetic_click_later(x, y, ms(400 + 300 * i as u64));
    }
    let pick = shelf::run(&mut plat, &mut cab, &catalog, &opts)?;
    println!("a sugestão jogou: {}", matches!(pick, Pick::Play { .. }));

    let mut cfg = Config::load(None)?;
    // L1 (o Q) passa a ser o W, que era do R1: os dois trocam.
    plat.push_synthetic_click_later(135, 243, ms(400));
    plat.push_synthetic_key_later("W", ms(700));
    // Esc cancela a troca do R2.
    plat.push_synthetic_click_later(785, 206, ms(1000));
    plat.push_synthetic_key_later("Escape", ms(1300));
    // imagem e som: a tela cheia fica como está, silencia o jogo.
    plat.push_synthetic_click_later(1100, 209, ms(1600));
    plat.push_synthetic_click_later(400, 260, ms(1900));
    // sistema: a língua. E "voltar".
    plat.push_synthetic_click_later(1100, 297, ms(2200));
    plat.push_synthetic_click_later(740, 318, ms(2500));
    plat.push_synthetic_click_later(1100, 760, ms(2800));
    settings::run(&mut plat, &mut cab, &mut cfg)?;
    let key = |b| cfg.keymap.key_for(b).map(|k| k.name());
    println!(
        "L1 = {:?}, R1 = {:?}, R2 = {:?}",
        key(PadButton::L),
        key(PadButton::R),
        key(PadButton::R2)
    );
    println!("mudo: {}, em inglês: {}", cfg.mute_game, lang() == Lang::En);
    let saved = Config::load(None)?;
    println!(
        "gravou: {}",
        saved.lang == Lang::En && saved.keymap.describe() == cfg.keymap.describe()
    );
    std::fs::remove_dir_all(&home)?;
    Ok(())
}
