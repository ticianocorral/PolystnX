//! Prova do `.poly` com um jogo de verdade: abre cada arquivo pelo mesmo
//! caminho que o app usa, roda N quadros e diz o serial, quantos discos o
//! core vê e a soma de todas as imagens — iguais para o `.chd` e o `.poly`:
//! `poly_boot <core> <bios> <pasta de trabalho> <quadros> <jogo>...`.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use polystnx_app::poly::playable;
use polystnx_domain::DiscId;
use polystnx_emulation::Core;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [core, bios, work, frames, games @ ..] = a.as_slice() else {
        anyhow::bail!("poly_boot <core> <bios> <pasta de trabalho> <quadros> <jogo>...");
    };
    let work = Path::new(work);
    for game in games.iter().map(Path::new) {
        let id = DiscId::from_path(game)?;
        let path = playable(game, &work.join("discos"))?;
        let save = work.join("save");
        std::fs::create_dir_all(&save)?;
        let mut core = Core::load(core)?;
        core.set_directories(Path::new(bios), &save);
        core.init();
        core.load_game(&path, &[])?;
        let mut seen = DefaultHasher::new();
        for _ in 0..frames.parse::<u32>()? {
            core.run();
            if let Some(f) = core.take_frame() {
                f.pixels.hash(&mut seen);
            }
        }
        println!(
            "{}: {} ({} disco/s), core vê {:?}, imagens {:016x}",
            game.file_name().unwrap_or_default().to_string_lossy(),
            id.serial,
            id.discs,
            core.num_images(),
            seen.finish()
        );
    }
    Ok(())
}
