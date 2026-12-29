//! Clica no "Criar .poly" da estante com um CHD de verdade, numa pasta de
//! dados temporária, e fotografa o antes, o durante e o depois:
//! `poly_button <jogo.chd> <capa.png> <pasta das fotos>`.
use std::path::Path;
use std::time::Duration;

use polystnx_app::dirs;
use polystnx_app::shelf::{self, Pick, ShelfOpts};
use polystnx_domain::{Catalog, Order};
use polystnx_platform::Platform;

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(e.to_string())
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [chd, cover, out] = a.as_slice() else {
        anyhow::bail!("poly_button <jogo.chd> <capa.png> <pasta das fotos>");
    };
    let out = Path::new(out);
    let home = std::env::temp_dir().join(format!("polystnx-botao-{}", std::process::id()));
    std::fs::create_dir_all(&home)?;
    std::env::set_var("HOME", &home);
    std::env::remove_var("XDG_DATA_HOME");
    let covers = dirs::assets_dir().join("cover");
    for d in [&dirs::roms_dir(), &covers, &dirs::config_dir()] {
        std::fs::create_dir_all(d)?;
    }
    std::fs::copy(chd, dirs::roms_dir().join("Jogo.chd"))?;
    std::fs::copy(cover, covers.join("Jogo.png"))?;

    let mut plat = Platform::new().map_err(err)?;
    let mut cab = plat
        .create_cabinet("PolystnX", 1280, 800, false)
        .map_err(err)?;
    let opts = |frames, name: &str| ShelfOpts {
        order: Order::Shelf,
        max_frames: Some(frames),
        shot: Some(out.join(name)),
        ..Default::default()
    };
    let open = || Catalog::open(&dirs::roms_dir(), &dirs::library_path()).map_err(err);

    let catalog = open()?;
    shelf::run(&mut plat, &mut cab, &catalog, &opts(30, "antes.bmp"))?;
    plat.push_synthetic_click_later(1100, 657, Duration::from_millis(400));
    // Um A/clique para jogar no meio da criação tem de ser ignorado.
    plat.push_synthetic_click_later(150, 430, Duration::from_millis(460));
    plat.push_synthetic_click_later(150, 430, Duration::from_millis(500));
    let pick = shelf::run(&mut plat, &mut cab, &catalog, &opts(900, "nada.bmp"))?;
    println!("pediu para reler: {}", matches!(pick, Pick::Refresh));

    let catalog = open()?;
    for e in catalog.list(Order::Name)? {
        println!("estante: {} ({})", e.title(), e.rom.path);
    }
    // Sem a pasta de arte: a capa só pode vir de dentro do arquivo.
    std::fs::remove_dir_all(dirs::assets_dir())?;
    shelf::run(&mut plat, &mut cab, &catalog, &opts(30, "depois.bmp"))?;
    let backup = dirs::app_root().join("backup/roms/Jogo.chd");
    println!("original no backup: {}", backup.is_file());
    std::fs::remove_dir_all(&home)?;
    Ok(())
}
