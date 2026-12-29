//! `poly` — monta, lista, confere, edita e extrai arquivos `.poly`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use polystnx_app::{dirs, poly};
use polystnx_domain::poly::{Builder, Kind, Poly, EXT};

const USO: &str = "\
uso:
  poly criar <jogo.chd|jogo.m3u>... [--assets pasta]   monta <jogo>.poly ao lado do original
  poly listar <jogo.poly>                              o que há dentro
  poly conferir <jogo.poly>...                         lê tudo e confere cada bloco
  poly por <jogo.poly> <nome=arquivo>...               põe ou troca (cover.png=capa.png)
  poly tirar <jogo.poly> <nome>...                     tira (manual.pdf)
  poly extrair <jogo.poly> [pasta]                     discos, arte, manual e infos

nomes que o app usa: cover, disc, logo e backcover (.png ou .jpg), manual.pdf e infos.json";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(out) => print!("{out}"),
        Err(e) => {
            eprintln!("poly: {e:#}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<String> {
    let Some((cmd, rest)) = args.split_first() else {
        bail!("{USO}");
    };
    match (cmd.as_str(), rest) {
        ("criar", [_, ..]) => create(rest),
        ("listar", [file]) => list(file),
        ("conferir", [_, ..]) => verify(rest),
        ("por", [file, items @ ..]) if !items.is_empty() => put(file, items),
        ("tirar", [file, names @ ..]) if !names.is_empty() => take(file, names),
        ("extrair", [file]) => extract(file, &Path::new(file).with_extension("")),
        ("extrair", [file, dir]) => extract(file, Path::new(dir)),
        ("-h" | "--help", _) => Ok(format!("{USO}\n")),
        _ => bail!("{USO}"),
    }
}

fn create(args: &[String]) -> Result<String> {
    let mut assets = dirs::assets_dir();
    let mut roms = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--assets" => assets = it.next().context("--assets precisa de uma pasta")?.into(),
            _ if a.starts_with("--") => bail!("opção desconhecida {a}\n{USO}"),
            _ => roms.push(PathBuf::from(a)),
        }
    }
    if roms.is_empty() {
        bail!("{USO}");
    }
    let mut out = String::new();
    for rom in roms {
        let dest = rom.with_extension(EXT);
        poly::pack(&assets, &rom, None, &dest)
            .with_context(|| format!("{out}{}", rom.display()))?;
        out += &format!("{}\n", dest.display());
    }
    Ok(out)
}

fn open(file: &str) -> Result<Poly> {
    Poly::open(file).with_context(|| file.to_string())
}

fn list(file: &str) -> Result<String> {
    let p = open(file)?;
    let m = p.manifest()?;
    let mut out = format!("{}  {}\n", m.title, m.serial);
    for e in p.entries() {
        out += &format!("  {:<40} {:>10} KB\n", e.name, e.len.div_ceil(1024));
    }
    Ok(out)
}

fn verify(files: &[String]) -> Result<String> {
    let mut out = String::new();
    let mut bad = 0;
    for file in files {
        match open(file).and_then(|p| Ok(p.verify()?)) {
            Ok(()) => out += &format!("ok    {file}\n"),
            Err(e) => {
                bad += 1;
                out += &format!("ERRO  {file}: {e:#}\n");
            }
        }
    }
    if bad > 0 {
        bail!("{bad} de {} com problema\n{out}", files.len());
    }
    Ok(out)
}

fn put(file: &str, items: &[String]) -> Result<String> {
    let mut b = Builder::from_poly(&open(file)?)?;
    for item in items {
        let (name, from) = item
            .split_once('=')
            .with_context(|| format!("espera nome=arquivo, veio {item:?}"))?;
        b.asset(name, fs::read(from).with_context(|| from.to_string())?)?;
    }
    b.write(Path::new(file))?;
    list(file)
}

fn take(file: &str, names: &[String]) -> Result<String> {
    let mut b = Builder::from_poly(&open(file)?)?;
    for name in names {
        if !b.remove_asset(name) {
            bail!("{file} não tem {name}");
        }
    }
    b.write(Path::new(file))?;
    list(file)
}

fn extract(file: &str, dir: &Path) -> Result<String> {
    let p = open(file)?;
    let mut out = String::new();
    for e in p.entries().iter().filter(|e| e.kind != Kind::Manifest) {
        let path = dir.join(&e.name);
        fs::create_dir_all(path.parent().unwrap_or(dir))?;
        // Nunca por cima de um arquivo que já está lá.
        let mut f =
            fs::File::create_new(&path).with_context(|| format!("gravando {}", path.display()))?;
        p.copy_to(e, &mut f)?;
        out += &format!("{}\n", path.display());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use polystnx_domain::poly::Manifest;

    fn cli(args: &[&str]) -> Result<String> {
        run(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn put_list_take_verify_extract() {
        let d = std::env::temp_dir().join(format!("poly-cli-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let p = |n: &str| d.join(n).to_string_lossy().into_owned();
        let chd = [b"MComprHD".as_slice(), &[7; 999]].concat();
        fs::write(p("J.chd"), &chd).unwrap();
        fs::write(p("capa.png"), b"capa").unwrap();
        let file = p("J.poly");
        Builder::new(Manifest::default(), &[d.join("J.chd")])
            .unwrap()
            .write(Path::new(&file))
            .unwrap();

        let item = format!("cover.png={}", p("capa.png"));
        assert!(cli(&["por", &file, &item]).unwrap().contains("cover.png"));
        assert!(cli(&["conferir", &file]).unwrap().starts_with("ok"));
        cli(&["extrair", &file, &p("fora")]).unwrap();
        assert_eq!(fs::read(d.join("fora/J.chd")).unwrap(), chd);
        assert_eq!(fs::read(d.join("fora/cover.png")).unwrap(), b"capa");
        assert!(
            cli(&["extrair", &file, &p("fora")]).is_err(),
            "sobrescreveu"
        );
        assert!(!cli(&["tirar", &file, "cover.png"])
            .unwrap()
            .contains("cover"));
        assert!(cli(&["tirar", &file, "cover.png"]).is_err());
        assert!(cli(&["conferir", &p("J.chd")]).is_err());
        assert!(cli(&["criar"]).is_err() && cli(&[]).is_err());
        fs::remove_dir_all(&d).unwrap();
    }
}
