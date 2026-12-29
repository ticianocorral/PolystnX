//! Fotos das telas fora do jogo (inicial, primeira vez, atualização,
//! estante, histórico e configurações) com jogos e capas inventados, numa
//! pasta de dados temporária — nada do usuário é lido nem tocado:
//! `cargo run -p polystnx-app --example menu_shots -- <pasta> [largura altura]`.
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use polystnx_app::config::{Config, ShelfTheme};
use polystnx_app::shelf::{self, Open, ShelfOpts};
use polystnx_app::{album, dirs, idle, settings};
use polystnx_domain::{Catalog, Order};
use polystnx_platform::{Cabinet, Platform};

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(e.to_string())
}

const GAMES: [(&str, (u8, u8, u8)); 11] = [
    ("Abobrinha Racing", (120, 190, 80)),
    ("Batata Quest", (200, 160, 90)),
    ("Cenoura Craze", (230, 140, 30)),
    ("Ervilha Force", (60, 160, 70)),
    ("Milho Maluco", (235, 200, 50)),
    ("Mundo do Tomate", (200, 40, 40)),
    ("Pimenta Magna - The Long Road to the Salad", (220, 70, 90)),
    ("Rúcula Noturna", (70, 110, 200)),
    ("Salada Mista 2", (150, 60, 160)),
    ("Super Alface", (40, 130, 110)),
    ("Tomate Verde", (90, 170, 60)),
];

/// Uma caixa de CD em ângulo, vazada: frente colorida e lombada escura.
fn cover(path: &Path, c: (u8, u8, u8)) -> anyhow::Result<()> {
    let (w, h) = (460u32, 420u32);
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let top = 0.02 + 0.07 * fx;
        let bottom = 0.99 - 0.06 * fx;
        if !(0.03..0.98).contains(&fx) || fy < top || fy > bottom {
            return image::Rgba([0, 0, 0, 0]);
        }
        let k = 1.15 - 0.5 * fy;
        let ring = ((fx - 0.56).powi(2) + (fy - 0.5).powi(2)).sqrt();
        let (r, g, b) = if fx < 0.13 {
            (34.0, 34.0, 40.0)
        } else if (0.2..0.24).contains(&ring) || ring < 0.07 {
            (240.0, 236.0, 226.0)
        } else {
            (c.0 as f32 * k, c.1 as f32 * k, c.2 as f32 * k)
        };
        image::Rgba([
            r.min(255.0) as u8,
            g.min(255.0) as u8,
            b.min(255.0) as u8,
            255,
        ])
    });
    img.save(path)?;
    Ok(())
}

/// A pasta de dados inventada: jogos, capas (três ficam sem) e tempos.
fn fake_data() -> anyhow::Result<()> {
    let roms = dirs::roms_dir();
    let covers = dirs::assets_dir().join("cover");
    for d in [&roms, &covers, &dirs::config_dir(), &dirs::saves_dir()] {
        std::fs::create_dir_all(d)?;
    }
    let mut cache = Vec::new();
    for (i, (name, color)) in GAMES.iter().enumerate() {
        let rom = roms.join(format!("{name}.chd"));
        std::fs::write(&rom, vec![0u8; 4096 * (i + 1)])?;
        let meta = std::fs::metadata(&rom)?;
        let at = meta.modified()?.duration_since(UNIX_EPOCH)?;
        cache.push(format!(
            r#"{:?}:{{"size":{},"mtime_secs":{},"mtime_nanos":{},"serial":"TEST-{i:05}","discs":1}}"#,
            rom.to_string_lossy(),
            meta.len(),
            at.as_secs(),
            at.subsec_nanos()
        ));
        if i % 4 != 1 {
            cover(&covers.join(format!("{name}.png")), *color)?;
        }
        if i % 2 == 0 {
            let title = polystnx_app::runner::rom_title(&rom);
            let secs = 40_000 / (i as u64 + 1);
            let path = dirs::saves_dir().join(title);
            std::fs::create_dir_all(&path)?;
            std::fs::write(path.join("playtime.txt"), secs.to_string())?;
        }
    }
    let names: Vec<String> = GAMES
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            format!(r#""TEST-{i:05}":{{"added_at":{i},"play_count":0,"title":{name:?}}}"#)
        })
        .collect();
    let store = format!("{{{}}}", names.join(","));
    std::fs::write(dirs::library_path(), store)?;
    let json = format!(r#"{{"entries":{{{}}}}}"#, cache.join(","));
    std::fs::write(dirs::config_dir().join("hashcache.json"), json)?;
    Ok(())
}

/// Prints guardados de alguns dos jogos, metade deles com nome.
fn fake_prints() -> anyhow::Result<()> {
    for (i, (name, (r, g, b))) in GAMES.iter().enumerate().take(5) {
        let dir = dirs::notes_dir().join(name);
        std::fs::create_dir_all(&dir)?;
        for slot in 1..=4u32 {
            let img = image::RgbImage::from_fn(320, 240, |x, y| {
                let ground = 150 + (x / 8 * slot + i as u32 * 7) % 40;
                let k = if y > ground { 90 } else { 255 - y / 2 };
                image::Rgb([r, g, b].map(|c| (*c as u32 * k / 255) as u8))
            });
            img.save(dir.join(format!("{slot:02}.png")))?;
        }
        let labels = r#"{"slots":{"1":{"label":"chefe final"},"3":{"label":"vida escondida"}}}"#;
        std::fs::write(dir.join("slots.json"), labels)?;
    }
    Ok(())
}

fn shoot_shelf(
    plat: &mut Platform,
    cab: &mut Cabinet,
    catalog: &Catalog,
    filter: Option<&str>,
    theme: ShelfTheme,
    open: Option<Open>,
    path: PathBuf,
) -> anyhow::Result<()> {
    let opts = ShelfOpts {
        order: Order::Shelf,
        max_frames: Some(30),
        shot: Some(path),
        preset_filter: filter.map(str::to_string),
        theme,
        night_pick: open.is_some(),
        open,
        ..Default::default()
    };
    shelf::run(plat, cab, catalog, &opts)?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().map(String::as_str).unwrap_or("menu-shots"));
    let num = |i: usize, d: u32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, h) = (num(1, 1280), num(2, 800));
    std::fs::create_dir_all(&out)?;
    let out = std::fs::canonicalize(out)?;
    let shot = |name: &str| out.join(format!("{name}-{w}x{h}.bmp"));

    // A pasta de dados do app sai de HOME (ou XDG_DATA_HOME, no Linux).
    let home = std::env::temp_dir().join(format!("polystnx-menu-{}", std::process::id()));
    std::fs::create_dir_all(&home)?;
    std::env::set_var("HOME", &home);
    std::env::remove_var("XDG_DATA_HOME");
    fake_data()?;

    let mut plat = Platform::new().map_err(err)?;
    let mut cab = plat.create_cabinet("PolyStnX", w, h, false).map_err(err)?;
    cab.set_capture_size(Some((w, h)));
    cab.set_nameplate(concat!(
        "PolyStnX v",
        env!("CARGO_PKG_VERSION"),
        "\nPCSX Rearmed r26"
    ));
    polystnx_app::console_art::load_brand_images(&mut cab);

    idle::capture_preview(&mut cab, 0.0, true, true, true, &shot("inicial"))?;
    idle::capture_preview(&mut cab, 0.0, true, false, false, &shot("primeira-vez"))?;
    idle::capture_update_preview(
        &mut cab,
        "v1.5.0",
        "## Novidades\n- A sala foi redesenhada: TV, painel, estante e configurações\n- **Caderno** com vários prints e notas fixados ao mesmo tempo, com setas para passar de um para o outro sem sair do jogo\n\n## Correções\n- Ícones dos saves com as cores certas\n",
        &shot("atualizacao"),
    )?;

    idle::capture_manual_preview(&mut cab, 1, &shot("manual"))?;
    idle::capture_manual_preview(&mut cab, 4, &shot("manual-texto"))?;

    let catalog = Catalog::open(&dirs::roms_dir(), &dirs::library_path()).map_err(err)?;
    shoot_shelf(
        &mut plat,
        &mut cab,
        &catalog,
        None,
        ShelfTheme::default(),
        None,
        shot("estante-nova"),
    )?;
    for i in [2, 5, 1, 7, 8] {
        catalog.mark_played(&format!("TEST-{i:05}")).map_err(err)?;
    }
    shoot_shelf(
        &mut plat,
        &mut cab,
        &catalog,
        None,
        ShelfTheme::default(),
        None,
        shot("estante"),
    )?;
    for i in [0, 3, 6] {
        catalog
            .set_favorite(&format!("TEST-{i:05}"), true)
            .map_err(err)?;
    }
    shoot_shelf(
        &mut plat,
        &mut cab,
        &catalog,
        None,
        ShelfTheme::default(),
        None,
        shot("estante-favoritos"),
    )?;
    let mut theme = ShelfTheme::default().cycle();
    while theme != ShelfTheme::default() {
        let name = format!("estante-{}", theme.as_str());
        shoot_shelf(
            &mut plat,
            &mut cab,
            &catalog,
            None,
            theme,
            None,
            shot(&name),
        )?;
        theme = theme.cycle();
    }
    let filter = Some("tomate");
    shoot_shelf(
        &mut plat,
        &mut cab,
        &catalog,
        filter,
        ShelfTheme::default(),
        None,
        shot("busca"),
    )?;
    let filter = Some("beterraba");
    shoot_shelf(
        &mut plat,
        &mut cab,
        &catalog,
        filter,
        ShelfTheme::default(),
        None,
        shot("busca-vazia"),
    )?;
    for (open, name) in [(Open::Night, "sugestao"), (Open::Search, "teclado")] {
        shoot_shelf(
            &mut plat,
            &mut cab,
            &catalog,
            None,
            ShelfTheme::default(),
            Some(open),
            shot(name),
        )?;
    }
    album::capture_preview(&mut cab, &dirs::notes_dir(), false, &shot("album-vazio"))?;
    fake_prints()?;
    album::capture_preview(&mut cab, &dirs::notes_dir(), false, &shot("album"))?;
    album::capture_preview(&mut cab, &dirs::notes_dir(), true, &shot("album-foto"))?;
    shelf::capture_history_preview(&mut cab, &catalog, &shot("historico"))?;
    shelf::capture_empty_preview(&mut cab, &shot("estante-vazia"))?;

    let cfg = Config::load(None)?;
    for sec in [
        "controls", "jogo", "imagem", "som", "estante", "sistema", "bios",
    ] {
        settings::capture_preview(&plat, &mut cab, &cfg, sec, &shot(&format!("config-{sec}")))?;
    }
    let _ = std::fs::remove_dir_all(&home);
    println!("fotos em {}", out.display());
    Ok(())
}
