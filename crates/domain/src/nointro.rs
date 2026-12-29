//! No-Intro DAT parsing (plan §4.1): canonical game titles by serial. No
//! network here — the app downloads the DAT itself when missing (setup
//! screen, `polystnx_app::dat_update`, from the libretro-database mirror)
//! or the user drops one at `polystnx_app::dirs::nointro_dat_path`.
//! Entirely optional: without it, the catalog falls back to the embedded
//! table or the file name.

use crate::chd_disc::normalize_serial;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum NoIntroError {
    #[error("could not read DAT {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("could not parse DAT: {0}")]
    Parse(#[from] roxmltree::Error),
}

/// Canonical game names by factory **serial** (`SLUS-00402`), which the
/// Redump/libretro DATs carry per game and which is exactly the identity the
/// disc scan already extracts.
pub struct NoIntroDat {
    by_serial: HashMap<String, String>,
    /// Índice pela **base** do serial: o DAT Redump registra variantes com
    /// sufixo (`SLUS-00923D` demo, `SLUS-00923GH` Greatest Hits), mas o
    /// `SYSTEM.CNF` do disco só carrega `SLUS-00923`. Primeiro registro com
    /// a mesma base vence (variantes com nomes diferentes são raras e
    /// indistinguíveis sem mais metadado).
    by_serial_base: HashMap<String, String>,
}

/// Child element of `<game>`, if present and non-empty, as plain text.
fn child_text<'a>(game: roxmltree::Node<'a, 'a>, tag: &str) -> Option<String> {
    let text = game
        .children()
        .find(|n| n.has_tag_name(tag))?
        .text()?
        .trim();
    (!text.is_empty()).then(|| text.to_string())
}

impl NoIntroDat {
    /// Parse a No-Intro DAT: either the Logiqx `<datafile>` XML a
    /// DAT-o-MATIC export produces (`<game name="...">` per title, with the
    /// serial in a `<serial>` child or on its `<rom>`s), or the clrmamepro
    /// text flavour the libretro-database mirror serves (the setup screen's
    /// download source, same data).
    pub fn load(path: &Path) -> Result<Self, NoIntroError> {
        let text = fs::read_to_string(path).map_err(|source| NoIntroError::Read {
            path: path.display().to_string(),
            source,
        })?;
        let by_serial = if text.trim_start().starts_with("clrmamepro") {
            parse_clrmamepro(&text)
        } else {
            let doc = roxmltree::Document::parse(&text)?;
            let mut by_serial = HashMap::new();
            for game in doc.descendants().filter(|n| n.has_tag_name("game")) {
                let Some(name) = game.attribute("name") else {
                    continue;
                };
                if let Some(serial) = child_text(game, "serial") {
                    insert_preferred(&mut by_serial, normalize_serial(&serial), name);
                }
                for rom in game.children().filter(|n| n.has_tag_name("rom")) {
                    if let Some(serial) = rom.attribute("serial") {
                        insert_preferred(&mut by_serial, normalize_serial(serial), name);
                    }
                }
            }
            by_serial
        };
        // A base do serial alimenta o índice de variantes — vale para os
        // dois sabores de DAT, que chegam aqui no mesmo mapa.
        let mut by_serial_base: HashMap<&str, (usize, &str)> = HashMap::new();
        for (serial, name) in &by_serial {
            let Some(base) = base_serial(serial) else {
                continue;
            };
            match by_serial_base.get(base) {
                // Empate de base: vence a entrada menos específica (retail
                // acima de Beta/Demo, menos tags, nome mais curto) e, entre
                // iguais, o serial mais curto — determinístico, diferente da
                // ordem do HashMap.
                Some((len, existing))
                    if entry_rank(existing) <= entry_rank(name)
                        && (entry_rank(existing) != entry_rank(name) || *len <= serial.len()) => {}
                _ => {
                    by_serial_base.insert(base, (serial.len(), name));
                }
            }
        }
        let by_serial_base = by_serial_base
            .into_iter()
            .map(|(k, (_, v))| (k.to_string(), v.to_string()))
            .collect();
        log::info!(
            "no-intro DAT: {} entradas por serial, de {}",
            by_serial.len(),
            path.display()
        );
        Ok(Self {
            by_serial,
            by_serial_base,
        })
    }

    /// PSX: o serial de fábrica (`SLUS-00402`) — o que o scan do disco já
    /// extrai — casa direto com o `serial` que o DAT Redump carrega; sem
    /// entrada exata, pela base (`SLUS-00923` acha as variantes `…D`/`…GH`).
    pub fn lookup_serial(&self, serial: &str) -> Option<&str> {
        let serial = normalize_serial(serial);
        self.by_serial
            .get(&serial)
            .or_else(|| base_serial(&serial).and_then(|b| self.by_serial_base.get(b)))
            .map(String::as_str)
    }
}

/// `SLUS-00923D` → `SLUS-00923`: os 10 primeiros caracteres quando o serial
/// normalizado tem o formato canônico (`LLLL-ddddd`) seguido de sufixo de
/// variante. `None` para um serial que nem tem base.
fn base_serial(serial: &str) -> Option<&str> {
    let b = serial.get(..10)?;
    let bytes = b.as_bytes();
    let shaped = bytes.len() == 10
        && bytes[..4].iter().all(u8::is_ascii_uppercase)
        && bytes[4] == b'-'
        && bytes[5..].iter().all(u8::is_ascii_digit);
    shaped.then_some(b)
}

/// The quoted value of a `key "value"` line (clrmamepro flavour) — `None`
/// unless the line is exactly that key with a quoted string on it.
fn clrmame_quoted(line: &str, key: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix(key)?.trim_start();
    let value = rest.strip_prefix('"')?.strip_suffix('"')?;
    Some(value.to_string())
}

/// O DAT registra variantes sob o MESMO serial (`SCUS-94204` retail e
/// `(Beta)`), e o mesmo serial pode aparecer em vários blocos — o último
/// `insert` vencia, pela ordem do arquivo/HashMap. `insert_preferred` mantém
/// a entrada menos "específica": sem marcador de compilação não-final
/// (Beta/Demo/Proto/Sample/Promo/Debug), menos tags entre parênteses, nome
/// mais curto.
fn entry_rank(name: &str) -> (usize, usize, usize) {
    let lower = name.to_ascii_lowercase();
    const MARKERS: [&str; 7] = [
        "(beta", "(demo", "(proto", "(sample", "(promo", "(debug", "(review",
    ];
    let marked = MARKERS.iter().filter(|m| lower.contains(*m)).count();
    let parens = name.matches('(').count();
    (marked, parens, name.len())
}

fn insert_preferred(map: &mut HashMap<String, String>, serial: String, name: &str) {
    match map.get(&serial) {
        Some(existing) if entry_rank(existing) <= entry_rank(name) => {}
        _ => {
            map.insert(serial, name.to_string());
        }
    }
}

/// Parse clrmamepro text (what `libretro-database`'s `metadat/no-intro/`
/// DATs — and the Redump `Sony - PlayStation` one the PSX app fetches —
/// are): a `clrmamepro (` header, then one `game (` block per title
/// carrying a quoted `name` and, on the block itself or inside its
/// `rom (` entry, a `serial`. Only what the lookup needs is kept.
fn parse_clrmamepro(text: &str) -> HashMap<String, String> {
    let mut by_serial = HashMap::new();
    let mut game: Option<String> = None;
    let mut in_rom = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("game (") {
            game = Some(String::new());
            in_rom = false;
            continue;
        }
        if line.starts_with("rom (") {
            in_rom = true;
        }
        if let Some(current) = game.as_mut() {
            if let Some(serial) = clrmame_quoted(line, "serial") {
                insert_preferred(&mut by_serial, normalize_serial(&serial), current);
            } else if !in_rom {
                if let Some(name) = clrmame_quoted(line, "name") {
                    *current = name;
                }
            }
        }
        if line == ")" {
            if in_rom {
                in_rom = false;
            } else {
                game = None;
            }
        }
    }
    by_serial
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_dat(contents: &str) -> std::path::PathBuf {
        // PID alone isn't unique enough — cargo runs tests in this file
        // concurrently on separate threads of the same process, and two
        // tests racing on one shared path could each load the other's
        // contents. Thread id disambiguates them, same fix `catalog.rs`'s
        // own temp-file tests already use.
        let path = std::env::temp_dir().join(format!(
            "polystnx-nointro-test-{}-{:?}.dat",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::write(&path, contents).unwrap();
        path
    }

    #[test]
    fn xml_flavour_reads_the_serial_from_the_game_or_the_rom() {
        let path = write_dat(
            r#"<?xml version="1.0"?>
<datafile>
  <game name="Tekken 3 (USA)">
    <serial>SLUS-00402</serial>
    <rom name="Tekken 3 (USA).bin" size="1" crc="deadbeef" md5="x" sha1="y"/>
  </game>
  <game name="Wild Arms (USA)">
    <rom name="Wild Arms (USA).bin" size="1" serial="SCUS-94608"/>
  </game>
</datafile>"#,
        );
        let dat = NoIntroDat::load(&path).unwrap();
        assert_eq!(dat.lookup_serial("SLUS-00402"), Some("Tekken 3 (USA)"));
        assert_eq!(dat.lookup_serial("SCUS-94608"), Some("Wild Arms (USA)"));
        assert!(dat.lookup_serial("SCUS-00000").is_none());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(NoIntroDat::load(Path::new("/does/not/exist.dat")).is_err());
    }

    #[test]
    fn clrmamepro_rom_line_does_not_overwrite_the_game_name() {
        let path = write_dat(
            r#"clrmamepro (
	name "Sony - PlayStation"
)

game (
	name "Wild Arms (USA)"
	rom (
		name "Wild Arms (USA).bin"
		serial "SCUS-94608"
	)
)
"#,
        );
        let dat = NoIntroDat::load(&path).unwrap();
        assert_eq!(dat.lookup_serial("SCUS-94608"), Some("Wild Arms (USA)"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn redump_serial_lookup_gives_the_canonical_name() {
        let path = write_dat(
            r#"clrmamepro (
	name "Sony - PlayStation"
)

game (
	name "Tekken 3 (USA)"
	region "USA"
	serial "SLUS-00402"
	rom ( name "Tekken 3 (USA) (Track 1).bin" size 632532768 crc 8131AF42 serial "SLUS-00402" )
)
"#,
        );
        let dat = NoIntroDat::load(&path).unwrap();
        assert_eq!(dat.lookup_serial("SLUS-00402"), Some("Tekken 3 (USA)"));
        assert_eq!(dat.lookup_serial("slus_004.02"), Some("Tekken 3 (USA)"));
        assert!(dat.lookup_serial("SCUS-00000").is_none());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn base_serial_matches_discs_the_dat_registers_as_variants() {
        // O caso real: o disco carrega SLUS-00923; o DAT Redump só tem as
        // variantes …D (demo) e …GH (Greatest Hits).
        let path = write_dat(
            r#"clrmamepro (
)

game (
	name "Resident Evil 3 - Nemesis (USA, Canada)"
	region "USA"
	serial "SLUS-00923D"
	rom ( name "a.bin" size 1 crc 00000001 )
)

game (
	name "Resident Evil 3 - Nemesis (USA, Canada) (GH)"
	region "USA"
	serial "SLUS-00923GH"
	rom ( name "b.bin" size 1 crc 00000002 )
)
"#,
        );
        let dat = NoIntroDat::load(&path).unwrap();
        assert_eq!(
            dat.lookup_serial("SLUS-00923"),
            Some("Resident Evil 3 - Nemesis (USA, Canada)")
        );
        // Exato continua vencendo a base.
        assert_eq!(
            dat.lookup_serial("SLUS-00923GH"),
            Some("Resident Evil 3 - Nemesis (USA, Canada) (GH)")
        );
        assert_eq!(base_serial("SLUS-00923"), Some("SLUS-00923"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn retail_wins_when_the_same_serial_has_a_beta_entry() {
        // O caso real do Spawn: retail e Beta compartilham o serial
        // SCUS-94204 — a estante nunca pode virar "(Beta)".
        let path = write_dat(
            r#"clrmamepro (
)

game (
	name "Spawn - The Eternal (USA) (Beta)"
	region "USA"
	serial "SCUS-94204"
	rom ( name "beta.bin" size 1 crc 00000001 )
)

game (
	name "Spawn - The Eternal (USA)"
	region "USA"
	serial "SCUS-94204"
	rom ( name "retail.bin" size 1 crc 00000002 )
)
"#,
        );
        let dat = NoIntroDat::load(&path).unwrap();
        assert_eq!(
            dat.lookup_serial("SCUS-94204"),
            Some("Spawn - The Eternal (USA)")
        );
        let _ = fs::remove_file(&path);
    }
}
