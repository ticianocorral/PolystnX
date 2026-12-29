//! Prints REAIS do site: as telas de verdade do app — catálogo real do
//! jogador, núcleo PCSX Rearmed real, disco real da biblioteca e a animação de inserção do disco pelo caminho de verdade
//! (`run_game`). Nenhum pixel é desenhado à mão aqui; tudo vem do app como
//! o jogador vê.
//!
//! Rodar: `site_screens_real <pasta> <disco> <quadro> [largura altura]`, com
//! `<disco>` sendo o nome do `.chd` sem a extensão — escreve BMPs na pasta
//! (inicial, estante, hero, cartanim/cart-NN). O jogo roda de verdade e
//! grava saves: use uma cópia da pasta de dados, apontada por `HOME`.
//! Converter para site/assets/ com
//! `sips -s format jpeg` e montar o GIF do disco com os frames cart-NN.

use std::path::PathBuf;

use polystnx_app::config::Config;
use polystnx_app::dirs;
use polystnx_app::idle;
use polystnx_app::runner::{self, GameSpec};
use polystnx_app::shelf::{self, ShelfOpts};
use polystnx_domain::{Catalog, NoIntroDat, Order};
use polystnx_platform::Platform;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, disco, quadro, size @ ..] = args.as_slice() else {
        anyhow::bail!("uso: site_screens_real <pasta> <disco> <quadro> [largura altura]");
    };
    let out = PathBuf::from(out);
    let quadro: u32 = quadro.parse()?;
    let num = |i: usize, d: u32| size.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, h) = (num(0, 1920), num(1, 1080));
    std::fs::create_dir_all(&out)?;

    let mut plat = Platform::new().map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let mut cab = plat
        .create_cabinet("PolyStnX", w, h, false)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    cab.set_capture_size(Some((w, h)));
    cab.set_nameplate(concat!(
        "PolyStnX v",
        env!("CARGO_PKG_VERSION"),
        "\nPCSX Rearmed r26"
    ));
    polystnx_app::console_art::load_brand_images(&mut cab);

    // --- Tela inicial de verdade: tubo em estática no AV 1, painel idle
    //     real ("Estante de games" + rodapé), sem prompts de setup. ---
    cab.clear_panel();
    idle::capture_preview(
        &mut cab,
        idle::RESTING_STATIC,
        true,
        true,
        true,
        &out.join("inicial.bmp"),
    )
    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    println!("wrote inicial.bmp");

    // --- Estante de verdade: catálogo real (os CHDs do jogador, capas da
    //     pasta assets/cover), cursor parado no primeiro tile. SEM cliques:
    //     clicar faz a estante sair por Pick::Play antes do frame do shot
    //     (e o estante.bmp nunca é gravado). ---
    let dat = NoIntroDat::load(&dirs::nointro_dat_path()).ok();
    let catalog = Catalog::open_with_dat(&dirs::roms_dir(), &dirs::library_path(), dat.as_ref())
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let opts = ShelfOpts {
        order: Order::Shelf,
        max_frames: Some(240),
        shot: Some(out.join("estante.bmp")),
        ..Default::default()
    };
    let _ = shelf::run(&mut plat, &mut cab, &catalog, &opts)?;
    println!("wrote estante.bmp");

    // --- Hero + animação do disco: o jogo da biblioteca rodando
    //     no núcleo real, com a arte do próprio jogador. Duas passadas: a
    //     primeira só salva os frames da inserção do disco e sai; a segunda
    //     roda até o frame do shot. Lançamento SEM card, igual ao app (a
    //     inserção de card é manual, pelo modal). ---
    let mut cfg = Config::load(None)?;
    let base = GameSpec {
        core: dirs::core_dir().join("pcsx_rearmed_libretro.dylib"),
        rom: dirs::roms_dir().join(format!("{disco}.chd")),
        system_dir: dirs::roms_dir().parent().unwrap().join("bios"),
        save_dir: dirs::saves_dir(),
        notes_dir: dirs::notes_dir(),
        shot: None,
        logo: Some(dirs::assets_dir().join("logo").join(format!("{disco}.png"))),
        card1: None,
        display_title: None,
        cartridge: Some(dirs::assets_dir().join("disc").join(format!("{disco}.png"))),
        shot_off: false,
        debug_note_capture: false,
        debug_shot_pause: false,
        debug_shot_modal: None,
        debug_cart_anim: None,
    };

    let mut anim = base.clone_shallow();
    anim.debug_cart_anim = Some(out.join("cartanim"));
    let _ = runner::run_game(&mut plat, &mut cab, &anim, &mut cfg)?;
    println!("wrote cartanim frames");

    let mut hero = base.clone_shallow();
    hero.shot = Some((out.join("hero.bmp"), quadro));
    let _ = runner::run_game(&mut plat, &mut cab, &hero, &mut cfg)?;
    println!("wrote hero.bmp");

    Ok(())
}

/// `GameSpec` não é `Clone` (nada pesado, mas campos todos simples) — um
/// helper mínimo para as duas passadas.
trait GameSpecExt {
    fn clone_shallow(&self) -> GameSpec;
}

impl GameSpecExt for GameSpec {
    fn clone_shallow(&self) -> GameSpec {
        GameSpec {
            core: self.core.clone(),
            rom: self.rom.clone(),
            system_dir: self.system_dir.clone(),
            save_dir: self.save_dir.clone(),
            notes_dir: self.notes_dir.clone(),
            shot: self.shot.clone(),
            logo: self.logo.clone(),
            card1: self.card1.clone(),
            display_title: self.display_title.clone(),
            cartridge: self.cartridge.clone(),
            shot_off: self.shot_off,
            debug_note_capture: self.debug_note_capture,
            debug_shot_pause: self.debug_shot_pause,
            debug_shot_modal: self.debug_shot_modal.clone(),
            debug_cart_anim: self.debug_cart_anim.clone(),
        }
    }
}
