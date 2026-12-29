//! O `.poly` no app: arte e manual lidos de dentro dele, o caminho que o
//! core abre e o "Criar .poly" da estante (formato em
//! [`polystnx_domain::poly`]).
//!
//! Um caminho **virtual** (`Tekken 3 (USA).poly/cover.png`) aponta para um
//! asset do contêiner. Assim o resto do app segue passando `PathBuf` de um
//! lado para o outro, e só quem lê bytes pergunta aqui.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{bail, Context, Result};
use polystnx_domain::poly::{Builder, Manifest, EXT, INFOS};
use polystnx_domain::{disc, infos, is_poly, DiscId, Poly};

const IMAGE_EXTS: [&str; 3] = ["png", "jpg", "jpeg"];
/// As pastas de `assets/` que entram no `.poly`, com o mesmo nome lá dentro.
const ART: [&str; 4] = ["cover", "disc", "logo", "backcover"];

/// `(arquivo .poly, asset)` quando `path` aponta para dentro de um `.poly`.
/// O asset pode estar numa pasta (`manual/001.jpg`).
pub(crate) fn split(path: &Path) -> Option<(PathBuf, String)> {
    let file = path
        .ancestors()
        .skip(1)
        .find(|p| is_poly(p) && p.is_file())?;
    let parts: Vec<&str> = path
        .strip_prefix(file)
        .ok()?
        .iter()
        .map(|c| c.to_str())
        .collect::<Option<_>>()?;
    Some((file.to_path_buf(), parts.join("/")))
}

/// `fs::read` que também lê de dentro de um `.poly`.
pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let Some((file, name)) = split(path) else {
        return fs::read(path);
    };
    let p = Poly::open(&file).map_err(std::io::Error::other)?;
    let e = p.asset(&name).ok_or(std::io::ErrorKind::NotFound)?;
    p.read(e).map_err(std::io::Error::other)
}

/// As imagens da pasta `dir` de dentro de `file`, como caminhos virtuais.
pub(crate) fn pages(file: &Path, dir: &str) -> Vec<PathBuf> {
    let Ok(p) = Poly::open(file) else {
        return Vec::new();
    };
    p.entries()
        .iter()
        .filter(|e| p.asset(&e.name).is_some())
        .filter(|e| e.name.strip_prefix(dir).is_some_and(|n| n.starts_with('/')))
        .filter(|e| crate::manual::is_page_name(&e.name))
        .map(|e| file.join(&e.name))
        .collect()
}

/// O asset `<stem>.<uma das exts>` do jogo `rom`, como caminho virtual.
/// `None` se `rom` não é um `.poly` ou não o tem.
pub fn asset(rom: &Path, stem: &str, exts: &[&str]) -> Option<PathBuf> {
    if !is_poly(rom) {
        return None;
    }
    let p = Poly::open(rom).ok()?;
    exts.iter()
        .map(|ext| format!("{stem}.{ext}"))
        .find(|n| p.asset(n).is_some())
        .map(|n| rom.join(n))
}

/// A arte `kind` (`cover`, `disc`, `logo`, `backcover`) de dentro do jogo.
pub fn art(rom: &Path, kind: &str) -> Option<PathBuf> {
    asset(rom, kind, &IMAGE_EXTS)
}

/// O caminho que o core abre. Um `.poly` de um disco é ele mesmo (começa com
/// o CHD). Com vários, o core precisa de um arquivo por disco: os discos 2
/// em diante são extraídos para `cache` e um `.m3u` junta todos. Fica só o
/// último jogo na pasta — são centenas de MB por disco.
pub fn playable(rom: &Path, cache: &Path) -> Result<PathBuf> {
    if !is_poly(rom) {
        return Ok(rom.to_path_buf());
    }
    let p = Poly::open(rom)?;
    let discs = p.discs();
    if discs.len() < 2 {
        return Ok(rom.to_path_buf());
    }
    let rom = fs::canonicalize(rom)?;
    let meta = fs::metadata(&rom)?;
    let stamp = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let title = crate::runner::sanitize_dir_name(&crate::runner::rom_title(&rom));
    let key = format!("{title}-{:x}-{:x}", meta.len(), stamp.as_nanos());
    let dir = cache.join(&key);
    if let Ok(old) = fs::read_dir(cache) {
        for e in old.flatten().filter(|e| e.file_name() != key.as_str()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
    fs::create_dir_all(&dir)?;
    let mut list = format!("{}\n", rom.display());
    for (i, d) in discs.iter().enumerate().skip(1) {
        let out = dir.join(format!("disco-{}.chd", i + 1));
        if fs::metadata(&out).map(|m| m.len()).ok() != Some(d.len) {
            let tmp = out.with_extension("tmp");
            let mut f = fs::File::create(&tmp)?;
            p.copy_to(d, &mut f)
                .with_context(|| format!("extraindo {}", d.name))?;
            fs::rename(&tmp, &out)?;
        }
        list += &format!("{}\n", out.display());
    }
    let m3u = dir.join(format!("{title}.m3u"));
    fs::write(&m3u, list)?;
    Ok(m3u)
}

/// As pastas do app que o empacotamento usa.
pub struct Folders {
    pub roms: PathBuf,
    pub assets: PathBuf,
    /// Para onde vão os discos soltos depois de empacotados.
    pub backup: PathBuf,
}

impl Folders {
    pub fn app() -> Self {
        Folders {
            roms: crate::dirs::roms_dir(),
            assets: crate::dirs::assets_dir(),
            backup: crate::dirs::app_root().join("backup").join("roms"),
        }
    }
}

/// Os arquivos do jogo `rom`: o `.chd`, ou o `.m3u` e os `.chd` dele.
fn game_files(rom: &Path) -> Result<(Vec<PathBuf>, Option<PathBuf>)> {
    let ext = rom.extension().unwrap_or_default().to_ascii_lowercase();
    if ext == "m3u" {
        let discs = disc::playlist(rom).map_err(anyhow::Error::msg)?;
        Ok((discs, Some(rom.to_path_buf())))
    } else if ext == "chd" {
        Ok((vec![rom.to_path_buf()], None))
    } else {
        bail!("{} não é .chd nem .m3u", rom.display())
    }
}

/// Monta o `.poly` de `rom` em `dest`: os discos, a arte e o manual de
/// `assets/` e as infos da tabela embutida. Não mexe nos originais.
pub fn pack(assets: &Path, rom: &Path, title: Option<&str>, dest: &Path) -> Result<()> {
    if dest.exists() {
        bail!("já existe {}", dest.display());
    }
    let (discs, _) = game_files(rom)?;
    let serial = DiscId::from_path(rom)?.serial;
    let found = infos::lookup(&serial);
    let title = title
        .map(str::to_string)
        .or_else(|| found.as_ref().map(|i| i.name.clone()))
        .unwrap_or_else(|| crate::runner::rom_title(rom));
    let manifest = Manifest {
        title: title.clone(),
        serial,
    };
    let mut b = Builder::new(manifest, &discs)?;
    let rom_str = rom.to_string_lossy();
    let mut add = |kind: &str, from: Option<PathBuf>| -> Result<()> {
        let Some(from) = from else { return Ok(()) };
        let ext = from.extension().unwrap_or_default().to_ascii_lowercase();
        let bytes = fs::read(&from).with_context(|| format!("lendo {}", from.display()))?;
        b.asset(&format!("{kind}.{}", ext.to_string_lossy()), bytes)?;
        Ok(())
    };
    for kind in ART {
        add(
            kind,
            crate::shelf::find_local_art(&assets.join(kind), &rom_str, Some(&title)),
        )?;
    }
    match crate::shelf::find_local_manual(&assets.join("manual"), &rom_str) {
        Some(dir) if dir.is_dir() => {
            for page in crate::manual::image_pages(&dir).unwrap_or_default() {
                let name = page.file_name().unwrap_or_default().to_string_lossy();
                let bytes = fs::read(&page).with_context(|| format!("lendo {}", page.display()))?;
                b.asset(&format!("manual/{name}"), bytes)?;
            }
        }
        file => add("manual", file)?,
    }
    if let Some(i) = &found {
        b.asset(INFOS, serde_json::to_vec_pretty(i)?)?;
    }
    b.write(dest)?;
    // Relê do disco rígido e confere tudo antes de alguém confiar nele.
    if let Err(e) = Poly::open(dest).and_then(|p| p.verify()) {
        let _ = fs::remove_file(dest);
        return Err(e).context("conferindo o .poly gravado");
    }
    Ok(())
}

/// Um nome livre para `path`: `x.chd`, `x (2).chd`, `x (3).chd`…
fn free_name(path: PathBuf) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    std::iter::once(path.clone())
        .chain((2..).map(|n| path.with_file_name(format!("{stem} ({n}).{ext}"))))
        .find(|p| fs::symlink_metadata(p).is_err())
        .unwrap()
}

/// "Criar .poly": empacota o jogo ao lado do original e leva os arquivos
/// soltos de `roms/` para o backup — nada é apagado. O que está fora de
/// `roms/` fica onde está. Se algo falhar, tudo volta ao que era.
pub fn convert(f: &Folders, rom: &Path, title: &str) -> Result<PathBuf> {
    let dest = rom.with_extension(EXT);
    pack(&f.assets, rom, Some(title), &dest)?;
    let (discs, list) = game_files(rom)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let result = list.into_iter().chain(discs).try_for_each(|from| {
        let Ok(rel) = from.strip_prefix(&f.roms) else {
            return Ok(());
        };
        // `roms/../x` também está fora de `roms/`; repetido no .m3u já foi.
        let outside = rel
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)));
        if outside || moved.iter().any(|(m, _)| *m == from) {
            return Ok(());
        }
        let to = free_name(f.backup.join(rel));
        fs::create_dir_all(to.parent().unwrap())?;
        fs::rename(&from, &to)?;
        moved.push((from, to));
        std::io::Result::Ok(())
    });
    if let Err(e) = result {
        for (from, to) in moved.iter().rev() {
            let _ = fs::rename(to, from);
        }
        let _ = fs::remove_file(&dest);
        return Err(e).context("guardando os discos soltos no backup");
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("poly-app-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        fs::canonicalize(d).unwrap()
    }

    /// Manual em pasta de imagens abre de dentro do `.poly`, na ordem dos
    /// números.
    #[test]
    fn reads_a_manual_made_of_images() {
        let d = tmp("manual-pasta");
        let mut b = Builder::from_poly(&Poly::open(game(&d, 1)).unwrap()).unwrap();
        for (n, w) in [("10.png", 8u32), ("2.png", 4)] {
            image::RgbaImage::new(w, 2).save(d.join(n)).unwrap();
            b.asset(&format!("manual/{n}"), fs::read(d.join(n)).unwrap())
                .unwrap();
        }
        let out = d.join("K.poly");
        b.write(&out).unwrap();
        let rom = out.to_string_lossy();
        let found = crate::shelf::find_local_manual(&d.join("nada"), &rom).unwrap();
        assert_eq!(found, out.join("manual"));
        assert_eq!(crate::manual::page_count(&found).unwrap(), 2);
        let page = |n| crate::manual::render_page(&found, n, 100).unwrap().unwrap();
        assert_eq!((page(1).w, page(2).w), (4, 8));
        fs::remove_dir_all(&d).unwrap();
    }

    fn game(dir: &Path, discs: u8) -> PathBuf {
        let chds: Vec<PathBuf> = (1..=discs)
            .map(|n| {
                let p = dir.join(format!("J (Disc {n}).chd"));
                fs::write(&p, [b"MComprHD".as_slice(), &[n; 5000]].concat()).unwrap();
                p
            })
            .collect();
        let mut b = Builder::new(Manifest::default(), &chds).unwrap();
        b.asset("cover.jpg", b"capa".to_vec()).unwrap();
        b.asset("manual.pdf", b"%PDF".to_vec()).unwrap();
        let path = dir.join("J.poly");
        b.write(&path).unwrap();
        path
    }

    #[test]
    fn art_and_manual_come_from_inside_the_file() {
        let d = tmp("art");
        let rom = game(&d, 1);
        let cover = art(&rom, "cover").unwrap();
        assert_eq!(cover, rom.join("cover.jpg"));
        assert_eq!(read(&cover).unwrap(), b"capa");
        assert!(art(&rom, "logo").is_none());
        assert!(read(&rom.join("logo.png")).is_err());
        assert_eq!(
            asset(&rom, "manual", &["pdf"]),
            Some(rom.join("manual.pdf"))
        );
        // Arquivo comum continua vindo do disco.
        fs::write(d.join("x.png"), b"solta").unwrap();
        assert_eq!(read(&d.join("x.png")).unwrap(), b"solta");
        assert!(art(&d.join("J (Disc 1).chd"), "cover").is_none());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn one_disc_plays_straight_from_the_file() {
        let d = tmp("um");
        let rom = game(&d, 1);
        let cache = d.join("cache");
        assert_eq!(playable(&rom, &cache).unwrap(), rom);
        assert!(!cache.exists(), "nada foi extraído");
        let chd = d.join("J (Disc 1).chd");
        assert_eq!(playable(&chd, &cache).unwrap(), chd);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn several_discs_become_a_playlist_and_only_the_last_game_stays() {
        let d = tmp("varios");
        let rom = game(&d, 3);
        let cache = d.join("cache");
        fs::create_dir_all(cache.join("jogo-antigo")).unwrap();
        let m3u = playable(&rom, &cache).unwrap();
        assert!(!cache.join("jogo-antigo").exists());
        let text = fs::read_to_string(&m3u).unwrap();
        let lines: Vec<&Path> = text.lines().map(Path::new).collect();
        assert_eq!(lines[0], rom);
        assert_eq!(lines.len(), 3);
        for (n, line) in lines.iter().enumerate().skip(1) {
            let src = d.join(format!("J (Disc {}).chd", n + 1));
            assert_eq!(fs::read(line).unwrap(), fs::read(src).unwrap());
        }
        // De novo: reaproveita; e um disco cortado é extraído outra vez.
        fs::write(lines[1], b"cortado").unwrap();
        assert_eq!(playable(&rom, &cache).unwrap(), m3u);
        assert_eq!(fs::metadata(lines[1]).unwrap().len(), 5008);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_disc_that_does_not_identify_is_left_alone() {
        let d = tmp("ruim");
        let (roms, backup) = (d.join("roms"), d.join("backup"));
        fs::create_dir_all(&roms).unwrap();
        let rom = roms.join("Ruim.chd");
        fs::write(&rom, b"MComprHD mas quebrado").unwrap();
        let f = Folders {
            roms: roms.clone(),
            assets: d.join("assets"),
            backup: backup.clone(),
        };
        assert!(convert(&f, &rom, "Ruim").is_err());
        assert!(rom.is_file() && !backup.exists());
        assert_eq!(fs::read_dir(&roms).unwrap().count(), 1);
        fs::remove_dir_all(&d).unwrap();
    }

    /// O caminho inteiro do botão com um CHD de verdade:
    /// `PSX_TEST_CHD=jogo.chd cargo test -p polystnx-app -- --ignored poly`.
    #[test]
    #[ignore = "precisa de um CHD real em PSX_TEST_CHD"]
    fn converts_a_real_two_disc_game() {
        let src = PathBuf::from(std::env::var_os("PSX_TEST_CHD").unwrap());
        let d = tmp("real");
        let roms = d.join("roms");
        fs::create_dir_all(roms.join("sub")).unwrap();
        fs::create_dir_all(d.join("assets/cover")).unwrap();
        fs::write(d.join("assets/cover/J.png"), b"capa").unwrap();
        fs::create_dir_all(d.join("assets/manual/J")).unwrap();
        fs::write(d.join("assets/manual/J/001.jpg"), b"p1").unwrap();
        fs::copy(&src, roms.join("sub/J (Disc 1).chd")).unwrap();
        fs::copy(&src, d.join("J (Disc 2).chd")).unwrap(); // fora de roms/
        let list = "sub/J (Disc 1).chd\n../J (Disc 2).chd\n";
        fs::write(roms.join("J.m3u"), list).unwrap();
        let f = Folders {
            roms: roms.clone(),
            assets: d.join("assets"),
            backup: d.join("backup/roms"),
        };
        let before = DiscId::from_path(&roms.join("J.m3u")).unwrap();
        let file = convert(&f, &roms.join("J.m3u"), "J").unwrap();
        assert_eq!(file, roms.join("J.poly"));
        let id = DiscId::from_path(&file).unwrap();
        assert_eq!((id.serial, id.discs), (before.serial, 2));
        assert_eq!(read(&art(&file, "cover").unwrap()).unwrap(), b"capa");
        assert_eq!(read(&file.join("manual/001.jpg")).unwrap(), b"p1");
        // Os de roms/ foram para o backup, na mesma subpasta; o de fora ficou.
        assert!(d.join("backup/roms/J.m3u").is_file());
        assert!(d.join("backup/roms/sub/J (Disc 1).chd").is_file());
        assert!(d.join("J (Disc 2).chd").is_file());
        // A estante passa a ver um jogo só.
        assert_eq!(polystnx_domain::scan(&roms).unwrap().len(), 1);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn backup_never_overwrites() {
        let d = tmp("livre");
        let p = d.join("J (USA).chd");
        assert_eq!(free_name(p.clone()), p);
        fs::write(&p, b"1").unwrap();
        assert_eq!(free_name(p), d.join("J (USA) (2).chd"));
        fs::remove_dir_all(&d).unwrap();
    }
}
