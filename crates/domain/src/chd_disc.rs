//! Leitura do serial de fábrica de dentro de um CHD (plano §2) — só o
//! caminho PVD → diretório raiz → `SYSTEM.CNF`, com o crate `chd` (Rust puro),
//! sem ler o disco inteiro.

use std::fs::File;
use std::path::Path;

/// O serial de fábrica do disco (`SLUS-00402`), lido do `SYSTEM.CNF` dentro
/// do CHD — a chave da identificação de discos do domínio (plano §2). O
/// caminho: PVD → diretório raiz → SYSTEM.CNF → linha
/// `BOOT = cdrom:\SERIAL;1`, normalizado para o formato Redump.
pub fn psx_serial(path: impl AsRef<Path>) -> Result<String, String> {
    let mut track = ChdTrack::open(path.as_ref().to_string_lossy().as_ref())?;
    let raw = boot_executable_name(&mut track)?;
    // Jogos com o exe em subdiretório (`BOOT = cdrom:\TEKKEN3\SLUS_004.02`)
    // — o serial é o nome de arquivo, não o caminho.
    let file = raw.rsplit('\\').next().unwrap_or(&raw);
    Ok(normalize_serial(file))
}

/// `SLUS_004.02` → `SLUS-00402`: maiúsculas, `_` vira `-`, ponto some — o
/// formato canônico que os bancos de serial (Redump/DuckStation) usam.
pub fn normalize_serial(raw: &str) -> String {
    raw.trim()
        .to_ascii_uppercase()
        .replace('_', "-")
        .replace('.', "")
}

/// Caminha PVD → raiz → `SYSTEM.CNF` e devolve o nome do executável de boot
/// (`SLUS_004.02`), cru como está no arquivo.
fn boot_executable_name(track: &mut ChdTrack) -> Result<String, String> {
    // PVD: setor 16, registro do diretório raiz em +156.
    let mut pvd = [0u8; 2048];
    if track.read_sector(16, &mut pvd) < 256 || &pvd[1..6] != b"CD001" {
        return Err("ISO9660: PVD não encontrado no setor 16".to_string());
    }
    let le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let root_extent = le(&pvd[156 + 2..156 + 6]);
    let root_size = le(&pvd[156 + 10..156 + 14]);

    // Diretório raiz: registros encadeados, nenhum cruza setor.
    let mut dir = vec![0u8; root_size.max(2048) as usize];
    for (i, chunk) in dir.chunks_mut(2048).enumerate() {
        track.read_sector(root_extent + i as u32, chunk);
    }
    let cnf = find_dir_entry(&dir, b"SYSTEM.CNF").ok_or("SYSTEM.CNF não está no diretório raiz")?;

    let mut text = vec![0u8; cnf.size.min(2048) as usize];
    track.read_sector(cnf.extent, &mut text);
    let text = String::from_utf8_lossy(&text);
    let boot = text
        .split('\n')
        .find(|l| l.trim_start().to_ascii_uppercase().starts_with("BOOT"))
        .ok_or("SYSTEM.CNF sem linha BOOT")?;
    let value = boot.split('=').nth(1).ok_or("linha BOOT sem valor")?;
    let value = value.trim();
    let value = value
        .strip_prefix("cdrom:")
        .unwrap_or(value)
        .trim_start_matches('\\');
    let end = value
        .find(|c: char| c == ';' || c.is_whitespace())
        .unwrap_or(value.len());
    if end == 0 {
        return Err("linha BOOT sem executável".to_string());
    }
    Ok(value[..end].to_string())
}

/// Um arquivo do diretório: extensão no disco e tamanho.
struct DirEntry {
    extent: u32,
    size: u32,
}

/// Procura `name` (sem sufixo `;versão`, caixa insensível) nos registros do
/// diretório já lido.
fn find_dir_entry(dir: &[u8], name: &[u8]) -> Option<DirEntry> {
    let mut pos = 0usize;
    while pos + 33 <= dir.len() {
        let len = dir[pos] as usize;
        if len == 0 {
            break; // fim dos registros neste setor/extent
        }
        let rec = &dir[pos..pos + len];
        let name_len = rec[32] as usize;
        let rec_name = &rec[33..33 + name_len];
        let base = match rec_name.iter().position(|&b| b == b';') {
            Some(i) => &rec_name[..i],
            None => rec_name,
        };
        let is_dir = rec[25] & 0b10 != 0;
        if !is_dir && base.eq_ignore_ascii_case(name) {
            let le = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            return Some(DirEntry {
                extent: le(&rec[2..6]),
                size: le(&rec[10..14]),
            });
        }
        pos += len;
    }
    None
}

// --- CHD reading (the `chd` crate) ------------------------------------------

/// Bytes per stored frame in a v5 CD CHD: 2352 raw sector + 96 subcode.
const CD_FRAME_SIZE: usize = 2448;
/// User data within the frame, per sector type — `(offset, len)`.
fn user_data_span(sector_type: &str) -> Option<(usize, usize)> {
    match sector_type {
        // sync(12) + header(4) → data
        "MODE1_RAW" => Some((16, 2048)),
        // sync(12) + header(4) + subheader(8) → data
        "MODE2_RAW" => Some((24, 2048)),
        // cooked images: data only
        "MODE1" => Some((0, 2048)),
        // subheader(8) → data
        "MODE2" => Some((8, 2048)),
        _ => None, // AUDIO etc.: sem dados de volume
    }
}

#[derive(Clone, Copy)]
struct TrackInfo {
    /// First frame of this track's data in CHD hunk space. PREGAP/POSTGAP
    /// frames are metadata-only — proven against a real CHD (`docs/fase-0.md`):
    /// the track extents must fit the hunk capacity, and they only do when
    /// pregaps don't count.
    start_frame: u32,
    frames: u32,
    data_offset: usize,
}

struct ChdTrack {
    chd: chd::Chd<File>,
    compressed: Vec<u8>,
    hunk_buf: Vec<u8>,
    frames_per_hunk: u32,
    tracks: Vec<TrackInfo>,
}

impl ChdTrack {
    fn open(path: &str) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mut meta_file = file.try_clone().map_err(|e| e.to_string())?;
        let mut chd = chd::Chd::open(file, None).map_err(|e| e.to_string())?;
        let hunk_size = chd.header().hunk_size() as usize;
        if hunk_size == 0 || !hunk_size.is_multiple_of(CD_FRAME_SIZE) {
            return Err(format!(
                "hunk de {hunk_size} bytes não é múltiplo de {CD_FRAME_SIZE} (não é CHD de CD-ROM?)"
            ));
        }
        let frames_per_hunk = (hunk_size / CD_FRAME_SIZE) as u32;

        let mut tracks = Vec::new();
        let mut next_frame = 0u32;
        let mut refs = chd.metadata_refs();
        #[allow(clippy::while_let_on_iterator)] // lending iterator: sem IntoIterator
        while let Some(entry) = refs.next() {
            let md = entry
                .read(&mut meta_file)
                .map_err(|e| format!("metadado CHD: {e}"))?;
            if md.metatag != chd::metadata::KnownMetadata::CdRomTrack as u32
                && md.metatag != chd::metadata::KnownMetadata::CdRomTrack2 as u32
            {
                continue;
            }
            let text = String::from_utf8_lossy(&md.value);
            let get = |key: &str| -> Option<&str> {
                // "TRACK:1 TYPE:MODE2_RAW SUBTYPE:NONE FRAMES:… PREGAP:… …"
                text.split_whitespace().find_map(|kv| kv.strip_prefix(key))
            };
            let (Some(fty), Some(frames)) = (get("TYPE:"), get("FRAMES:")) else {
                continue;
            };
            let Some((data_offset, _)) = user_data_span(fty) else {
                continue; // audio/subcode-only track
            };
            let frames: u32 = frames.parse().map_err(|e| format!("FRAMES: {e}"))?;
            tracks.push(TrackInfo {
                start_frame: next_frame,
                frames,
                data_offset,
            });
            next_frame = next_frame
                .checked_add(frames)
                .ok_or("disco com frames demais")?;
        }
        if tracks.is_empty() {
            return Err("nenhuma trilha de dados no CHD".to_string());
        }

        Ok(ChdTrack {
            chd,
            compressed: Vec::new(),
            hunk_buf: vec![0; hunk_size],
            frames_per_hunk,
            tracks,
        })
    }

    fn read_sector(&mut self, sector: u32, out: &mut [u8]) -> usize {
        let Some(track) = self
            .tracks
            .iter()
            .find(|t| sector >= t.start_frame && sector < t.start_frame + t.frames)
            .copied()
        else {
            return 0;
        };
        if out.is_empty() {
            return 0;
        }
        let (off, len) = (track.data_offset, 2048);
        let mut done = 0usize;
        let mut sector = sector;
        while done < out.len() {
            let frame = (sector - track.start_frame) as usize;
            let hunk_n = frame / self.frames_per_hunk as usize;
            let in_hunk = (frame % self.frames_per_hunk as usize) * CD_FRAME_SIZE;
            if self.load_hunk(hunk_n).is_err() {
                break;
            }
            let src = &self.hunk_buf[in_hunk + off..in_hunk + off + len];
            let n = src.len().min(out.len() - done);
            out[done..done + n].copy_from_slice(&src[..n]);
            done += n;
            sector += 1;
        }
        done
    }

    fn load_hunk(&mut self, hunk_n: usize) -> Result<(), String> {
        let mut hunk = self.chd.hunk(hunk_n as u32).map_err(|e| e.to_string())?;
        hunk.read_hunk_in(&mut self.compressed, &mut self.hunk_buf)
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}
