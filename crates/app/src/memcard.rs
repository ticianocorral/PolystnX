//! Leitura e gestão de memory cards PSX (`.mcr`, 128 KB — plano §3 e plan
//! revision "crud para memory cards"). O formato: 16 blocos de 8 KB, cada
//! bloco 64 quadros de 128 bytes. O bloco 0 é o cabeçalho ("MC" + strings
//! da Sony) e os seus quadros 1..15 são o DIRETÓRIO: 128 bytes por slot —
//! estado (livre/apagado/em uso), código de produto e título. O bloco de
//! cada save repete o título no seu quadro 0 e traz a paleta (16 cores
//! RGB555) + os ícones 16×16 4bpp nos quadros 1..3.

use polystnx_platform::tr;
use std::io;
use std::path::{Path, PathBuf};

/// Tamanho canônico do card: 16 blocos × 8 KB.
pub const CARD_SIZE: usize = 131_072;
const BLOCK: usize = 8_192;
const FRAME: usize = 128;

/// Um save dentro do card (um "bloco" do diretório).
pub struct CardSave {
    /// Título do save (campo SJIS do card — na prática quase sempre ASCII;
    /// bytes inválidos caem no código de produto).
    pub title: String,
    /// Código de produto ("SCUS-94163") ou identificador do save.
    pub product: String,
    /// Ícone 16×16 em RGBA (16×16×4 bytes), primeiro ícone do save.
    pub icon: Option<Vec<u8>>,
    /// Os blocos que o save ocupa (1..=15), na ordem da cadeia.
    pub blocks: Vec<u8>,
}

/// O retrato de um card no disco.
pub struct CardInfo {
    /// Quantos dos 15 slots de save estão em uso.
    pub used: u8,
    /// Os saves, na ordem do diretório.
    pub saves: Vec<CardSave>,
}

/// Quantos slots de save estão em uso num card (ou num SRAM cru de 128 KB)
/// — a MESMA regra do [`inspect`]: (00 00) fresco, A0 formatado-livre,
/// (51 51) apagado, (FF FF) fim de cadeia; QUALQUER outro magic, inclusive
/// o (51 00) do Tekken 3, é slot EM USO. O runner usa isso para o sync do
/// card (o contador antigo tratava 51 00 como livre e "perdia" saves).
pub fn used_slots(bytes: &[u8]) -> u8 {
    if bytes.len() < CARD_SIZE {
        return 0;
    }
    (1..=15usize)
        .filter(|slot| {
            let (b0, b1) = (bytes[slot * FRAME], bytes[slot * FRAME + 1]);
            !((b0 == 0 && b1 == 0)
                || b0 == 0xA0
                || (b0 == 0x51 && b1 == 0x51)
                || (b0 == 0xFF && b1 == 0xFF))
        })
        .count() as u8
}

/// Lê e interpreta um card. `None` se o arquivo não é um card válido
/// (tamanho errado ou sem o "MC" mágico do bloco 0).
pub fn inspect(path: &Path) -> Option<CardInfo> {
    let bytes = fs_read(path)?;
    if bytes.len() != CARD_SIZE || &bytes[0..2] != b"MC" {
        return None;
    }
    let mut saves = Vec::new();
    let mut chained = [false; 16];
    for slot in 1..=15usize {
        // O quadro `slot` do bloco 0 é a entrada de diretório do slot.
        let dir = &bytes[slot * FRAME..(slot + 1) * FRAME];
        let (b0, b1) = (dir[0], dir[1]);
        // Livre: (00 00) card fresco, (A0 00) formatado-vazio (o padrão da
        // BIOS do Rearmed ao formatar), (51 51) apagado-fresco, (FF FF)
        // fim-de-cadeia. QUALQUER outro magic = em uso — o Tekken 3, por
        // exemplo, grava os saves com (51 00) e a BIOS lê normalmente (o
        // filtro antigo tratava 0x51 como apagado universal e os saves do
        // Tekken desapareciam do seletor).
        if (b0 == 0 && b1 == 0)
            || b0 == 0xA0
            || (b0 == 0x51 && b1 == 0x51)
            || (b0 == 0xFF && b1 == 0xFF)
            // Apagado pelo gerenciador da BIOS.
            || ((0xA1..=0xA3).contains(&b0) && b1 == 0)
            // Continuação de um save que já entrou na lista.
            || chained[slot]
        {
            continue;
        }
        let blocks = chain(&bytes, slot);
        for &b in &blocks {
            chained[b as usize] = true;
        }
        let save = &bytes[slot * BLOCK..(slot + 1) * BLOCK];
        let head = &save[0..FRAME];
        // Um slot em uso tem conteúdo no quadro 0 do seu bloco (título,
        // produto, paleta) — guarda contra entradas órfãs.
        if head.iter().skip(8).all(|&b| b == 0) {
            continue;
        }
        // O save de verdade abre com "SC": o título vem logo depois (até 32
        // letras Shift-JIS) e o código do jogo está no nome do arquivo, no
        // diretório ("BASLUS-00402...").
        let real = &head[0..2] == b"SC";
        let real_title = if real {
            shift_jis_title(&head[0x04..0x44])
        } else {
            String::new()
        };
        let real_code = if real {
            readable(trim_ascii(&dir[0x0A..0x1E]))
                .chars()
                .skip(2)
                .take(10)
                .collect()
        } else {
            String::new()
        };
        // Título/produto em ASCII (jogos ocidentais) OU Shift-JIS (jogos
        // japoneses gravam SJIS mesmo em discos US — o Tekken 3 grava até o
        // CÓDIGO de produto em full-width: "ＥＫＫＥＮ　...").
        let code = readable(trim_ascii(&head[0x08..0x14]));
        let sjis_code = shift_jis_title(&head[0x08..0x14]);
        let code = if !code.is_empty() {
            code
        } else if !sjis_code.is_empty() {
            sjis_code
        } else {
            trim_ascii(&head[0x14..0x1C])
        };
        let ident = trim_ascii(&head[0x14..0x1C]);
        let ascii = readable(trim_ascii(&head[0x1C..0x38]));
        let sjis = shift_jis_title(&head[0x1C..0x38]);
        let title = if !ascii.is_empty() {
            ascii
        } else if !sjis.is_empty() {
            sjis
        } else {
            code.clone()
        };
        let product = if code.is_empty() { ident } else { code };
        saves.push(CardSave {
            title: if real_title.is_empty() {
                title
            } else {
                real_title
            },
            product: if real_code.is_empty() {
                product
            } else {
                real_code
            },
            icon: decode_icon(head, save),
            blocks,
        });
    }
    Some(CardInfo {
        used: saves.iter().map(|s| s.blocks.len() as u8).sum(),
        saves,
    })
}

/// Os blocos do save que começa em `first`, seguindo os ponteiros do
/// diretório. Só entram continuações de verdade (0x52 no meio, 0x53 no fim),
/// então um ponteiro sem sentido encerra a cadeia.
fn chain(card: &[u8], first: usize) -> Vec<u8> {
    let mut blocks = vec![first as u8];
    let mut at = first;
    while blocks.len() < 15 {
        let dir = &card[at * FRAME..(at + 1) * FRAME];
        let next = u16::from_le_bytes([dir[0x08], dir[0x09]]) as usize + 1;
        if next > 15 || blocks.contains(&(next as u8)) {
            break;
        }
        if !matches!(card[next * FRAME], 0x52 | 0x53) {
            break;
        }
        blocks.push(next as u8);
        at = next;
    }
    blocks
}

/// "bloco 1", "blocos 1 a 3", "blocos 2, 5 e 9".
pub fn blocks_label(blocks: &[u8]) -> String {
    match blocks {
        [] => String::new(),
        [b] => tr!(format!("block {b}"), format!("bloco {b}")),
        [a, .., z] if blocks.windows(2).all(|w| w[1] == w[0] + 1) && blocks.len() > 2 => {
            tr!(format!("blocks {a} to {z}"), format!("blocos {a} a {z}"))
        }
        [head @ .., z] => {
            let head: Vec<String> = head.iter().map(u8::to_string).collect();
            format!("blocos {} e {z}", head.join(", "))
        }
    }
}

/// Cria um card formatado e vazio ("Cartão N.mcr", primeiro nome livre) e
/// devolve o caminho. O cabeçalho é o frame canônico "MC" + strings Sony;
/// o diretório nasce todo livre e o corpo é 0xFF, como os cards de fábrica.
pub fn create_blank(dir: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let n = (1..)
        .find(|n| !dir.join(format!("Cartão {n}.mcr")).exists())
        .unwrap_or(1);
    let path = dir.join(format!("Cartão {n}.mcr"));

    let mut card = vec![0u8; CARD_SIZE];
    card[0..2].copy_from_slice(b"MC");
    let sony1 = b"Sony Electronic Inc.";
    let sony2 = b"Sony Computer Entertainment";
    card[4..4 + sony1.len()].copy_from_slice(sony1);
    card[28..28 + sony2.len()].copy_from_slice(sony2);
    card[0x70..0x72].copy_from_slice(&[0x00, 0xFF]);
    // Corpo livre: a partir do bloco 1, tudo 0xFF — o diretório (quadros
    // 1..15 do bloco 0) já nasce 00 00, as entradas livres.
    for b in card[BLOCK..].iter_mut() {
        *b = 0xFF;
    }
    polystnx_domain::fsutil::write_atomic(&path, card)?;
    Ok(path)
}

/// Pode gravar a SRAM (com `sram_used` saves) por cima de `dest`?
/// Recusa — com o motivo — quando o arquivo existe mas não é um card de
/// 128 KB legível (DexDrive `.gme`, `.mcd` com cabeçalho, erro de leitura:
/// o slot ficou vazio na sessão e gravar ali destruiria o original) e
/// quando a SRAM vem sem saves sobre um card com saves. Arquivo que não
/// existe pode ser criado.
pub fn overwrite_check(dest: &Path, sram_used: usize) -> Result<(), String> {
    let bytes = match std::fs::read(dest) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{} não lê ({e})", dest.display())),
    };
    if bytes.len() != CARD_SIZE || &bytes[0..2] != b"MC" {
        return Err(format!(
            "{} não é um card .mcr de 128 KB ({} bytes)",
            dest.display(),
            bytes.len()
        ));
    }
    let dest_used = used_slots(&bytes) as usize;
    if sram_used == 0 && dest_used > 0 {
        return Err(format!(
            "SRAM do core sem saves e {} com {dest_used} save(s)",
            dest.display()
        ));
    }
    Ok(())
}

/// Apaga o arquivo do card.
pub fn delete(path: &Path) -> io::Result<()> {
    std::fs::remove_file(path)
}

/// Renomeia o card (o stem vira o nome; `.mcr` preservado). Devolve o novo
/// caminho. Nomes de arquivo proibidos viram "_".
pub fn rename(path: &Path, new_name: &str) -> io::Result<PathBuf> {
    let clean: String = new_name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "nome vazio"));
    }
    let new_path = path.with_file_name(clean).with_extension("mcr");
    // `rename` do Unix substitui o destino em silêncio: "A" → "B" com um
    // B.mcr existente apagava o B. Só segue se o destino não existe ou é o
    // MESMO arquivo (só a caixa muda, num APFS/NTFS sem distinção).
    if new_path != path {
        if let Ok(dst) = std::fs::metadata(&new_path) {
            if !same_file(&std::fs::metadata(path)?, &dst) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "já existe um card com esse nome",
                ));
            }
        }
    }
    std::fs::rename(path, &new_path)?;
    Ok(new_path)
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    // Sem inode à mão: na dúvida, recusa (o pior caso é pedir outro nome).
    false
}

/// O nome do card (stem do arquivo) — o que vai no adesivo do slot.
/// `None` para caminho vazio/sem nome.
pub fn card_name(path: Option<&Path>) -> Option<String> {
    path.and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
}

fn fs_read(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

fn trim_ascii(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let trimmed: &[u8] = bytes[..end].strip_suffix(b" ").unwrap_or(&bytes[..end]);
    String::from_utf8_lossy(trimmed).into_owned()
}

/// Título gravado em Shift-JIS (jogos japoneses/europeus com saves JP),
/// decodificado para a UI. Vazio se os bytes não formarem SJIS razoável
/// (títulos ASCII caem no `readable` antes de chegarem aqui).
fn shift_jis_title(bytes: &[u8]) -> String {
    let trimmed: &[u8] = {
        let end = bytes
            .iter()
            .rposition(|b| *b != 0 && *b != 0x20 && *b != 0x81 && *b != 0x40)
            .map_or(0, |p| p + 1);
        &bytes[..end]
    };
    // Full-width → ASCII já na decodificação: jogos JP gravam títulos e
    // códigos na meia-largura japonesa (ＴＨＥ　ＢＡＴＴＬＥ, o Tekken 3
    // até o código de produto) — o fonte da UI não tem glifo pra esses
    // caracteres e cada um aparecia como "?" no modal de saves.
    let decoded = normalize_fullwidth(encoding_rs::SHIFT_JIS.decode(trimmed).0.into_owned());
    let cleaned = decoded.trim().to_string();
    // SJIS decodifica quase qualquer coisa: aceita só se ficou razoável
    // (sem os losangos de substituição em excesso).
    let bad = cleaned.matches('\u{FFFD}').count();
    if !cleaned.is_empty() && bad * 4 <= cleaned.chars().count() {
        cleaned
    } else {
        String::new()
    }
}

/// Forma full-width (Ｆｕｌｌｗｉｄｔｈ) → ASCII: o bloco U+FF01..U+FF5E
/// é o espelho fixo do ASCII (Ａ→A, １→1) e o U+3000 é o espaço largo.
fn normalize_fullwidth(s: String) -> String {
    s.chars()
        .map(|c| match c {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// SJIS cai mal em UTF-8: só aceita título ASCII imprimível; o resto vira
/// vazio e o chamador usa o código de produto no lugar.
fn readable(s: String) -> String {
    let ok = !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    if ok {
        s
    } else {
        String::new()
    }
}

/// Decodifica o primeiro ícone do save: paleta RGB555 de 16 cores no quadro
/// 0 (0x60..0x80; o vermelho nos bits baixos) e o bitmap 4bpp 16×16 no
/// quadro 1, com o pixel da esquerda no meio byte baixo. A cor 0 é
/// transparente, como no hardware.
fn decode_icon(head: &[u8], save: &[u8]) -> Option<Vec<u8>> {
    let mut palette = [0u16; 16];
    for (i, c) in palette.iter_mut().enumerate() {
        let at = 0x60 + i * 2;
        if at + 1 >= head.len() {
            return None;
        }
        *c = u16::from_le_bytes([head[at], head[at + 1]]);
    }
    if palette.iter().all(|&c| c == 0) {
        return None; // save sem ícone
    }
    let bitmap = &save[FRAME..FRAME + 128];
    let mut rgba = vec![0u8; 16 * 16 * 4];
    for px in 0..256usize {
        let v = palette[((bitmap[px / 2] >> if px % 2 == 0 { 0 } else { 4 }) & 0xF) as usize];
        let (r, g, b) = (
            (v & 0x1F) as u32,
            ((v >> 5) & 0x1F) as u32,
            ((v >> 10) & 0x1F) as u32,
        );
        let a = if v == 0 { 0 } else { 255 };
        let at = px * 4;
        rgba[at] = (r * 255 / 31) as u8;
        rgba[at + 1] = (g * 255 / 31) as u8;
        rgba[at + 2] = (b * 255 / 31) as u8;
        rgba[at + 3] = a;
    }
    Some(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Um card sintético com um save (título, produto, paleta e ícone) —
    /// a base da validação do `inspect`.
    fn card_with_one_save() -> Vec<u8> {
        let mut card = vec![0u8; CARD_SIZE];
        card[0..2].copy_from_slice(b"MC");
        // diretório do slot 1: 54 51 = em uso
        card[FRAME] = 0x54;
        card[FRAME + 1] = 0x51;
        let block_at = BLOCK;
        card[block_at + 0x08..block_at + 0x08 + 10].copy_from_slice(b"SLUS-00879");
        card[block_at + 0x1C..block_at + 0x1C + 17].copy_from_slice(b"FINAL FANTASY VII");
        // paleta: 16 cinzas (a 0 com o bit STP = preto opaco)
        for i in 0..16u16 {
            let v = if i == 0 {
                0x8000
            } else {
                (i << 10) | (i << 5) | i
            };
            card[block_at + 0x60 + (i as usize) * 2] = (v & 0xFF) as u8;
            card[block_at + 0x61 + (i as usize) * 2] = (v >> 8) as u8;
        }
        // ícone: índice crescente 1..16
        for (px, b) in card[block_at + FRAME..block_at + FRAME + 128]
            .iter_mut()
            .enumerate()
        {
            *b = ((px % 8) as u8) << 4 | ((px + 4) % 8) as u8;
        }
        card
    }

    #[test]
    fn inspect_extracts_title_product_and_icon() {
        let dir = std::env::temp_dir().join(format!("mc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Teste.mcr");
        std::fs::write(&path, card_with_one_save()).unwrap();

        let info = inspect(&path).expect("card válido");
        assert_eq!(info.used, 1);
        let save = &info.saves[0];
        assert_eq!(save.title, "FINAL FANTASY VII");
        assert_eq!(save.product, "SLUS-00879");
        let icon = save.icon.as_ref().expect("ícone decodificado");
        assert_eq!(icon.len(), 16 * 16 * 4);
        // opaco em todo lugar (nenhuma cor 0 na paleta)
        assert!(icon.chunks(4).all(|c| c[3] == 255));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn inspect_rejects_garbage() {
        let dir = std::env::temp_dir().join(format!("mc-test2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lixo.mcr");
        std::fs::write(&path, b"a").unwrap();
        assert!(inspect(&path).is_none());
        // 128 KB sem o "MC" mágico: rejeitado também
        let path = dir.join("sem-mc.mcr");
        std::fs::write(&path, vec![0u8; CARD_SIZE]).unwrap();
        assert!(inspect(&path).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn blank_formatted_card_counts_as_empty() {
        // O par que a trava de sincronização do runner distingue: card
        // FORMATADO em branco (a BIOS do Rearmed formata com A0 00 em todos
        // os slots — "sem card" pro jogo, mas é um card válido) tem
        // `used == 0`; qualquer save real (o Tekken grava 51 00) conta como
        // em uso. Escrever o primeiro por cima do segundo era o apagão.
        let dir = std::env::temp_dir().join(format!("mc-test4-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut blank = vec![0u8; CARD_SIZE];
        blank[0..2].copy_from_slice(b"MC");
        for slot in 1..=15usize {
            blank[slot * FRAME] = 0xA0;
        }
        let path = dir.join("vazio.mcr");
        std::fs::write(&path, &blank).unwrap();
        assert_eq!(inspect(&path).expect("válido").used, 0);

        // Tekken 3: entrada de diretório (51 00) — em uso, NÃO é apagado.
        let mut tekken = blank.clone();
        tekken[FRAME] = 0x51;
        tekken[FRAME + 1] = 0x00;
        let block_at = BLOCK;
        tekken[block_at + 0x08..block_at + 0x08 + 10].copy_from_slice(b"SLUS-01344");
        let path = dir.join("tekken.mcr");
        std::fs::write(&path, &tekken).unwrap();
        assert_eq!(inspect(&path).expect("válido").used, 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tekken_fullwidth_sjis_reads_as_ascii() {
        // O Tekken 3 grava título e código na meia-largura japonesa
        // (ＴＨＥ　ＢＡＴＴＬＥ) — decodificados, os caracteres não têm
        // glifo no fonte da UI e apareciam como "????????????" no modal.
        // A normalização full-width → ASCII é o que o usuário lê.
        let dir = std::env::temp_dir().join(format!("mc-test5-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let mut card = vec![0u8; CARD_SIZE];
        card[0..2].copy_from_slice(b"MC");
        // slot 1 EM USO (51 00 — a regra do used_slots/inspect) e corpo
        // preenchido como um save real.
        card[FRAME] = 0x51;
        card[FRAME + 1] = 0x00;
        let (title_sjis, _enc, _had) =
            encoding_rs::SHIFT_JIS.encode("ＴＨＥ　ＢＡＴＴＬＥ　ＢＥＧ");
        let (code_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("ＥＫＫＥＮ");
        let block_at = BLOCK;
        card[block_at + 0x08..block_at + 0x08 + code_sjis.len()].copy_from_slice(&code_sjis);
        card[block_at + 0x1C..block_at + 0x1C + title_sjis.len()].copy_from_slice(&title_sjis);
        let path = dir.join("tekken.mcr");
        std::fs::write(&path, &card).unwrap();

        let info = inspect(&path).expect("válido");
        assert_eq!(info.used, 1);
        assert_eq!(info.saves[0].title, "THE BATTLE BEG");
        assert_eq!(info.saves[0].product, "EKKEN");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_real_save_spans_its_chain_and_keeps_its_colors() {
        let dir = std::env::temp_dir().join(format!("mc-test-chain-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut card = vec![0u8; CARD_SIZE];
        card[0..2].copy_from_slice(b"MC");
        for slot in 1..=15usize {
            card[slot * FRAME] = 0xA0;
        }
        // Um save de 3 blocos: 1 -> 2 -> 5 (ponteiros contam a partir de 0).
        for (slot, state, next) in [(1usize, 0x51u8, 1u16), (2, 0x52, 4), (5, 0x53, 0xFFFF)] {
            card[slot * FRAME] = state;
            card[slot * FRAME + 8..slot * FRAME + 10].copy_from_slice(&next.to_le_bytes());
            card[slot * BLOCK..(slot + 1) * BLOCK].fill(0x11);
        }
        card[FRAME + 0x0A..FRAME + 0x0A + 19].copy_from_slice(b"BASLUS-00402TEKKEN3");
        // Um save apagado não conta.
        card[7 * FRAME] = 0xA1;
        card[7 * BLOCK..8 * BLOCK].fill(0x22);
        let (title, _, _) = encoding_rs::SHIFT_JIS.encode("ＴＥＫＫＥＮ　３");
        card[BLOCK..BLOCK + FRAME].fill(0);
        card[BLOCK..BLOCK + 2].copy_from_slice(b"SC");
        card[BLOCK + 4..BLOCK + 4 + title.len()].copy_from_slice(&title);
        // Cor 1 = vermelho puro; o pixel da esquerda usa a cor 1, o vizinho a 0.
        card[BLOCK + 0x62..BLOCK + 0x64].copy_from_slice(&0x001Fu16.to_le_bytes());
        card[BLOCK + FRAME] = 0x01;
        let path = dir.join("t3.mcr");
        std::fs::write(&path, &card).unwrap();

        let info = inspect(&path).expect("válido");
        assert_eq!((info.used, info.saves.len()), (3, 1));
        let save = &info.saves[0];
        assert_eq!(save.title, "TEKKEN 3");
        assert_eq!(save.product, "SLUS-00402");
        assert_eq!(save.blocks, [1, 2, 5]);
        let icon = save.icon.as_ref().unwrap();
        assert_eq!(&icon[0..4], &[255, 0, 0, 255]);
        assert_eq!(icon[7], 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn blocks_read_like_a_sentence() {
        assert_eq!(blocks_label(&[4]), "bloco 4");
        assert_eq!(blocks_label(&[1, 2]), "blocos 1 e 2");
        assert_eq!(blocks_label(&[1, 2, 3]), "blocos 1 a 3");
        assert_eq!(blocks_label(&[1, 2, 5]), "blocos 1, 2 e 5");
    }

    #[test]
    fn rename_sanitizes_and_keeps_extension() {
        let dir = std::env::temp_dir().join(format!("mc-test3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Velho.mcr");
        std::fs::write(&path, card_with_one_save()).unwrap();
        let new = rename(&path, "Meu/Card:2").expect("renomeia");
        assert_eq!(new.file_name().unwrap(), "Meu_Card_2.mcr");
        assert!(new.exists());
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rename_refuses_to_clobber_another_card() {
        let dir =
            std::env::temp_dir().join(format!("mc-test-rename-clobber-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("A.mcr");
        let b = dir.join("B.mcr");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, card_with_one_save()).unwrap();
        let err = rename(&a, "B").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&b).unwrap(), card_with_one_save());
        assert!(a.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn overwrite_check_guards_foreign_and_full_cards() {
        let dir = std::env::temp_dir().join(format!("mc-test-overwrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // não existe: pode criar
        assert!(overwrite_check(&dir.join("novo.mcr"), 0).is_ok());
        // formato estranho (DexDrive): nunca
        let gme = dir.join("dex.mcr");
        std::fs::write(&gme, vec![1u8; CARD_SIZE + 3904]).unwrap();
        assert!(overwrite_check(&gme, 3).is_err());
        // card com save: SRAM vazia não, SRAM com save sim
        let full = dir.join("full.mcr");
        std::fs::write(&full, card_with_one_save()).unwrap();
        assert!(overwrite_check(&full, 0).is_err());
        assert!(overwrite_check(&full, 1).is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }
}
