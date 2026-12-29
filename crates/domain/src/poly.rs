//! O contêiner `.poly`: um arquivo por jogo com os discos, as infos, a arte
//! e o manual. Saves, notas e memory cards ficam fora.
//!
//! ```text
//! disco 1    o CHD, intacto, a partir do byte 0
//! blocos     discos 2, 3… | cover.png, disc.png, manual.pdf… | manifest.json
//! índice     nº de blocos, e por bloco: tipo, nome, offset, tamanho, crc32
//! rodapé     offset, tamanho e crc32 do índice | versão | flags | POLYSTNX   (32 bytes)
//! ```
//!
//! O disco vem na frente porque o core lê o CHD direto do disco rígido, pelo
//! caminho: um `.poly` **é** um CHD válido com dados a mais no fim, então o
//! jogo abre sem extrair centenas de MB. Inteiros em little-endian. Nada é
//! comprimido aqui: CHD, PNG, JPEG e PDF já são.

use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Extensão do arquivo.
pub const EXT: &str = "poly";
/// As infos do jogo (o [`crate::InfosData`] em JSON).
pub const INFOS: &str = "infos.json";

const MAGIC: &[u8; 8] = b"POLYSTNX";
const CHD_MAGIC: &[u8; 8] = b"MComprHD";
const VERSION: u16 = 1;
const FOOTER_LEN: u64 = 32;
/// Tetos para um arquivo malformado ou hostil não pedir memória à toa.
const MAX_INDEX: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_ASSET: u64 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PolyError {
    #[error("não é um arquivo .poly")]
    NotPoly,
    #[error(".poly versão {0}, mais nova que este PolystnX entende")]
    NewerVersion(u16),
    #[error(".poly malformado: {0}")]
    Malformed(&'static str),
    #[error("{0} corrompido (crc32 não confere)")]
    Corrupt(String),
    #[error("{0} não é um CHD")]
    NotChd(String),
    #[error("manifest.json inválido: {0}")]
    Manifest(#[from] serde_json::Error),
    #[error("{0}")]
    Io(#[from] io::Error),
}

type Result<T> = std::result::Result<T, PolyError>;

/// O que um bloco guarda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Manifest,
    /// Um CHD; o nome é o do arquivo de origem.
    Disc,
    /// `cover.png`, `disc.png`, `logo.png`, `backcover.png`, `manual.pdf`,
    /// `infos.json`…
    Asset,
}

/// Uma entrada do índice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub name: String,
    pub len: u64,
    offset: u64,
    crc32: u32,
}

/// O `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Manifest {
    /// Nome do jogo (`Tekken 3 (USA)`).
    pub title: String,
    /// Serial do primeiro disco (`SLUS-00402`).
    #[serde(default)]
    pub serial: String,
}

/// `true` se a extensão de `path` é `.poly`.
pub fn is_poly(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXT))
}

/// Nome seguro: relativo, sem `..` nem barra invertida ou dois-pontos — a
/// extração grava por ele.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes(b.try_into().unwrap())
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes(b.try_into().unwrap())
}
fn le64(b: &[u8]) -> u64 {
    u64::from_le_bytes(b.try_into().unwrap())
}

fn parse_index(idx: &[u8], limit: u64) -> Result<Vec<Entry>> {
    const SHORT: PolyError = PolyError::Malformed("índice curto");
    let count = le32(idx.get(..4).ok_or(SHORT)?) as usize;
    if count > MAX_ENTRIES {
        return Err(PolyError::Malformed("blocos demais"));
    }
    let mut out: Vec<Entry> = Vec::new();
    let mut i = 4;
    for _ in 0..count {
        let head = idx.get(i..i + 4).ok_or(SHORT)?;
        let kind = match head[0] {
            1 => Kind::Manifest,
            2 => Kind::Disc,
            3 => Kind::Asset,
            _ => return Err(PolyError::Malformed("tipo de bloco desconhecido")),
        };
        if head[1] != 0 {
            return Err(PolyError::Malformed("compressão desconhecida"));
        }
        let name_len = le16(&head[2..4]) as usize;
        i += 4;
        let name = std::str::from_utf8(idx.get(i..i + name_len).ok_or(SHORT)?)
            .map_err(|_| PolyError::Malformed("nome não é UTF-8"))?
            .to_string();
        i += name_len;
        let nums = idx.get(i..i + 20).ok_or(SHORT)?;
        i += 20;
        let (offset, len) = (le64(&nums[..8]), le64(&nums[8..16]));
        if !valid_name(&name) {
            return Err(PolyError::Malformed("nome inválido"));
        }
        if offset.checked_add(len).is_none_or(|end| end > limit) {
            return Err(PolyError::Malformed("bloco fora do arquivo"));
        }
        let max = match kind {
            Kind::Manifest => MAX_MANIFEST,
            Kind::Asset => MAX_ASSET,
            Kind::Disc => u64::MAX,
        };
        if len > max {
            return Err(PolyError::Malformed("bloco grande demais para o tipo"));
        }
        out.push(Entry {
            kind,
            name,
            len,
            offset,
            crc32: le32(&nums[16..20]),
        });
    }
    match out.iter().find(|e| e.kind == Kind::Disc) {
        Some(d) if d.offset == 0 => Ok(out),
        _ => Err(PolyError::Malformed("o disco 1 não está no começo")),
    }
}

/// Um `.poly` aberto: só o índice em memória.
#[derive(Debug, Clone)]
pub struct Poly {
    path: PathBuf,
    entries: Vec<Entry>,
}

impl Poly {
    /// Abre `path` lendo só o rodapé e o índice.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let mut f = File::open(path)?;
        let total = f.metadata()?.len();
        if total < FOOTER_LEN {
            return Err(PolyError::NotPoly);
        }
        let mut foot = [0u8; FOOTER_LEN as usize];
        f.seek(SeekFrom::Start(total - FOOTER_LEN))?;
        f.read_exact(&mut foot)?;
        if &foot[24..] != MAGIC {
            return Err(PolyError::NotPoly);
        }
        let version = le16(&foot[16..18]);
        if version > VERSION {
            return Err(PolyError::NewerVersion(version));
        }
        let (offset, len) = (le64(&foot[..8]), u64::from(le32(&foot[8..12])));
        if len > MAX_INDEX || offset.checked_add(len) != Some(total - FOOTER_LEN) {
            return Err(PolyError::Malformed("índice fora do lugar"));
        }
        let mut idx = vec![0u8; len as usize];
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(&mut idx)?;
        if crc32fast::hash(&idx) != le32(&foot[12..16]) {
            return Err(PolyError::Corrupt("índice".into()));
        }
        Ok(Poly {
            path: path.to_path_buf(),
            entries: parse_index(&idx, offset)?,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Os discos, na ordem do jogo; o primeiro começa no byte 0.
    pub fn discs(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| e.kind == Kind::Disc)
            .collect()
    }

    /// O asset `name` (`cover.png`, `manual.pdf`).
    pub fn asset(&self, name: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.kind == Kind::Asset && e.name == name)
    }

    /// Copia o bloco para `out` e confere o CRC32 no fim.
    pub fn copy_to(&self, entry: &Entry, out: &mut impl Write) -> Result<()> {
        let mut f = File::open(&self.path)?;
        f.seek(SeekFrom::Start(entry.offset))?;
        let (n, crc) = pump(&mut f.take(entry.len), out)?;
        if n != entry.len || crc != entry.crc32 {
            return Err(PolyError::Corrupt(entry.name.clone()));
        }
        Ok(())
    }

    /// Um asset (ou o manifest) inteiro em memória. Disco não: use
    /// [`Poly::copy_to`].
    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        if entry.kind == Kind::Disc {
            return Err(PolyError::Malformed("disco não cabe em memória"));
        }
        let mut out = Vec::new();
        self.copy_to(entry, &mut out)?;
        Ok(out)
    }

    pub fn manifest(&self) -> Result<Manifest> {
        let e = self
            .entries
            .iter()
            .find(|e| e.kind == Kind::Manifest)
            .ok_or(PolyError::Malformed("sem manifest.json"))?;
        Ok(serde_json::from_slice(&self.read(e)?)?)
    }

    /// As infos gravadas no arquivo, se houver e forem legíveis.
    pub fn infos(&self) -> Option<crate::InfosData> {
        let bytes = self.read(self.asset(INFOS)?);
        bytes
            .and_then(|b| Ok(serde_json::from_slice(&b)?))
            .map_err(|e| log::warn!("{}: {INFOS}: {e}", self.path.display()))
            .ok()
    }

    /// Lê o arquivo inteiro e confere cada bloco.
    pub fn verify(&self) -> Result<()> {
        self.manifest()?;
        self.entries
            .iter()
            .try_for_each(|e| self.copy_to(e, &mut io::sink()))
    }
}

/// Copia tudo em pedaços; devolve quantos bytes e o CRC32 deles.
fn pump(from: &mut impl Read, to: &mut impl Write) -> io::Result<(u64, u32)> {
    let mut buf = vec![0u8; 1 << 20];
    let mut crc = crc32fast::Hasher::new();
    let mut total = 0;
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok((total, crc.finalize())),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        crc.update(&buf[..n]);
        to.write_all(&buf[..n])?;
        total += n as u64;
    }
}

/// De onde vem um disco: um pedaço de um arquivo que já existe.
struct Source {
    name: String,
    path: PathBuf,
    offset: u64,
    len: u64,
}

/// Monta um `.poly`.
pub struct Builder {
    pub manifest: Manifest,
    discs: Vec<Source>,
    assets: Vec<(String, Vec<u8>)>,
}

impl Builder {
    /// A partir dos `.chd` do jogo, em ordem.
    pub fn new(manifest: Manifest, chds: &[PathBuf]) -> Result<Self> {
        if chds.is_empty() {
            return Err(PolyError::Malformed("nenhum disco"));
        }
        let mut discs = Vec::new();
        for path in chds {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut head = [0u8; 8];
            let mut f = File::open(path)?;
            if f.read_exact(&mut head).is_err() || &head != CHD_MAGIC || !valid_name(&name) {
                return Err(PolyError::NotChd(path.display().to_string()));
            }
            discs.push(Source {
                name,
                len: f.metadata()?.len(),
                path: path.clone(),
                offset: 0,
            });
        }
        Ok(Builder {
            manifest,
            discs,
            assets: Vec::new(),
        })
    }

    /// Tudo de um `.poly` que já existe, para trocar assets e gravar de novo.
    pub fn from_poly(p: &Poly) -> Result<Self> {
        let discs = p.discs().into_iter().map(|e| Source {
            name: e.name.clone(),
            path: p.path.clone(),
            offset: e.offset,
            len: e.len,
        });
        let mut b = Builder {
            manifest: p.manifest()?,
            discs: discs.collect(),
            assets: Vec::new(),
        };
        for e in p.entries.iter().filter(|e| e.kind == Kind::Asset) {
            b.assets.push((e.name.clone(), p.read(e)?));
        }
        Ok(b)
    }

    /// Acrescenta (ou troca) o asset `name`.
    pub fn asset(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        if !valid_name(name) {
            return Err(PolyError::Malformed("nome inválido"));
        }
        if bytes.len() as u64 > MAX_ASSET {
            return Err(PolyError::Malformed("asset passa de 256 MB"));
        }
        self.remove_asset(name);
        self.assets.push((name.to_string(), bytes));
        Ok(())
    }

    /// Tira o asset `name`; `false` se não havia.
    pub fn remove_asset(&mut self, name: &str) -> bool {
        let before = self.assets.len();
        self.assets.retain(|(n, _)| n != name);
        self.assets.len() != before
    }

    /// Grava em `path` de forma atômica (temporário oculto + rename). O
    /// disco 1 entra por `fs::copy`, que no APFS e no Btrfs é um clone:
    /// instantâneo e sem ocupar o dobro do espaço.
    pub fn write(&self, path: &Path) -> Result<()> {
        let mut tmp = std::ffi::OsString::from(".");
        tmp.push(path.file_name().unwrap_or_default());
        tmp.push(".tmp");
        let tmp = path.with_file_name(tmp);
        let done = self
            .write_tmp(&tmp)
            .and_then(|()| Ok(fs::rename(&tmp, path)?));
        if done.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        done
    }

    fn write_tmp(&self, tmp: &Path) -> Result<()> {
        let first = &self.discs[0];
        fs::copy(&first.path, tmp)?;
        // `copy` traz as permissões: um CHD só-leitura não daria para emendar.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(tmp, fs::Permissions::from_mode(0o644))?;
        }
        // O aviso do clippy é sobre o Unix; aqui só tira o atributo só-leitura.
        #[cfg(not(unix))]
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut perm = fs::metadata(tmp)?.permissions();
            perm.set_readonly(false);
            fs::set_permissions(tmp, perm)?;
        }
        let mut file = fs::OpenOptions::new().read(true).write(true).open(tmp)?;
        file.set_len(first.len)?;
        // O CRC sai da cópia, não da origem: é ela que tem de estar inteira.
        let (len, crc) = pump(&mut file, &mut io::sink())?;
        if len != first.len {
            return Err(PolyError::Malformed("o disco mudou durante a cópia"));
        }
        let mut out = BufWriter::with_capacity(1 << 20, file);
        let mut index = Vec::new();
        let mut at = 0u64;
        let mut add = |code: u8, name: &str, len: u64, crc: u32| {
            index.extend_from_slice(&[code, 0]);
            index.extend_from_slice(&(name.len() as u16).to_le_bytes());
            index.extend_from_slice(name.as_bytes());
            index.extend_from_slice(&at.to_le_bytes());
            index.extend_from_slice(&len.to_le_bytes());
            index.extend_from_slice(&crc.to_le_bytes());
            at += len;
        };
        add(2, &first.name, len, crc);
        for d in &self.discs[1..] {
            let mut f = File::open(&d.path)?;
            f.seek(SeekFrom::Start(d.offset))?;
            let (len, crc) = pump(&mut f.take(d.len), &mut out)?;
            if len != d.len {
                return Err(PolyError::Malformed("o disco mudou durante a cópia"));
            }
            add(2, &d.name, len, crc);
        }
        for (name, bytes) in &self.assets {
            out.write_all(bytes)?;
            add(3, name, bytes.len() as u64, crc32fast::hash(bytes));
        }
        let manifest = serde_json::to_vec_pretty(&self.manifest)?;
        out.write_all(&manifest)?;
        add(
            1,
            "manifest.json",
            manifest.len() as u64,
            crc32fast::hash(&manifest),
        );

        let count = (self.discs.len() + self.assets.len() + 1) as u32;
        let mut index_all = count.to_le_bytes().to_vec();
        index_all.append(&mut index);
        out.write_all(&index_all)?;
        out.write_all(&at.to_le_bytes())?;
        out.write_all(&(index_all.len() as u32).to_le_bytes())?;
        out.write_all(&crc32fast::hash(&index_all).to_le_bytes())?;
        out.write_all(&VERSION.to_le_bytes())?;
        out.write_all(&[0; 6])?; // flags, reservado
        out.write_all(MAGIC)?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("poly-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn chd(dir: &Path, name: &str, fill: u8) -> PathBuf {
        let mut b = CHD_MAGIC.to_vec();
        b.resize(3_000_000, fill);
        let p = dir.join(name);
        fs::write(&p, b).unwrap();
        p
    }

    fn sample(dir: &Path) -> Builder {
        let discs = [chd(dir, "J (Disc 1).chd", 1), chd(dir, "J (Disc 2).chd", 2)];
        let m = Manifest {
            title: "J (USA)".into(),
            serial: "SLUS-00001".into(),
        };
        let mut b = Builder::new(m, &discs).unwrap();
        b.asset("cover.png", b"capa".to_vec()).unwrap();
        b.asset("manual.pdf", b"%PDF".to_vec()).unwrap();
        b
    }

    fn disc_bytes(p: &Poly, n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        p.copy_to(p.discs()[n], &mut out).unwrap();
        out
    }

    #[test]
    fn roundtrip_starts_with_the_untouched_chd() {
        let d = tmp("roundtrip");
        let path = d.join("J.poly");
        sample(&d).write(&path).unwrap();
        let p = Poly::open(&path).unwrap();
        p.verify().unwrap();
        assert_eq!(p.manifest().unwrap().serial, "SLUS-00001");
        let first = fs::read(d.join("J (Disc 1).chd")).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(&first));
        assert_eq!(disc_bytes(&p, 0), first);
        assert_eq!(
            disc_bytes(&p, 1),
            fs::read(d.join("J (Disc 2).chd")).unwrap()
        );
        assert_eq!(p.read(p.asset("cover.png").unwrap()).unwrap(), b"capa");
        assert!(p.read(p.discs()[0]).is_err(), "disco não vai para a RAM");
        // Só o .poly e os dois discos: nenhum temporário para trás.
        assert_eq!(fs::read_dir(&d).unwrap().count(), 3);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn rewriting_in_place_keeps_the_discs() {
        let d = tmp("rewrite");
        let path = d.join("J.poly");
        sample(&d).write(&path).unwrap();
        let mut b = Builder::from_poly(&Poly::open(&path).unwrap()).unwrap();
        b.asset("cover.png", b"nova".to_vec()).unwrap();
        assert!(b.remove_asset("manual.pdf") && !b.remove_asset("nada"));
        b.write(&path).unwrap();
        let p = Poly::open(&path).unwrap();
        p.verify().unwrap();
        assert_eq!(p.discs().len(), 2);
        assert_eq!(disc_bytes(&p, 1)[8], 2);
        assert_eq!(p.read(p.asset("cover.png").unwrap()).unwrap(), b"nova");
        assert!(p.asset("manual.pdf").is_none());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn damage_is_caught() {
        let d = tmp("damage");
        let path = d.join("J.poly");
        sample(&d).write(&path).unwrap();
        let good = fs::read(&path).unwrap();
        let put = |b: &[u8]| {
            fs::write(&path, b).unwrap();
            Poly::open(&path)
        };
        // Um byte do disco 2: abre, mas a conferência acusa o disco certo.
        let mut bad = good.clone();
        bad[4_000_000] ^= 0xFF;
        let e = put(&bad).unwrap().verify().unwrap_err();
        assert!(
            matches!(&e, PolyError::Corrupt(n) if n.contains("Disc 2")),
            "{e}"
        );
        // Índice mexido, versão do futuro, cortado, outro arquivo.
        let mut bad = good.clone();
        let n = bad.len();
        bad[n - 40] ^= 0xFF;
        assert!(matches!(put(&bad), Err(PolyError::Corrupt(_))));
        let mut bad = good.clone();
        bad[n - 16] = 9;
        assert!(matches!(put(&bad), Err(PolyError::NewerVersion(9))));
        assert!(matches!(put(&good[..n - 5]), Err(PolyError::NotPoly)));
        assert!(matches!(put(&good[5..]), Err(PolyError::Malformed(_))));
        assert!(matches!(put(b"curto"), Err(PolyError::NotPoly)));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_chds_and_safe_names_get_in() {
        let d = tmp("names");
        let iso = d.join("x.chd");
        fs::write(&iso, b"nao e um chd").unwrap();
        assert!(matches!(
            Builder::new(Manifest::default(), &[iso]),
            Err(PolyError::NotChd(_))
        ));
        assert!(Builder::new(Manifest::default(), &[]).is_err());
        let mut b = sample(&d);
        for bad in [
            "",
            "/etc/x",
            "../x",
            "a/../../x",
            "a\\b",
            "C:x",
            "a//b",
            "./a",
        ] {
            assert!(b.asset(bad, vec![]).is_err(), "{bad:?}");
        }
        fs::remove_dir_all(&d).unwrap();
    }
}
