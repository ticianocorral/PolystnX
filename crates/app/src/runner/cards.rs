//! Runner: cards (extraído de `runner/mod.rs`, sem mudança de comportamento).

use super::*;

/// O arquivo que o PCSX Rearmed usa para o card do SLOT 2 (o core o cria
/// no save dir com memcard2 habilitado e o escreve ao sair).
/// O arquivo do card do SLOT 1 no PCSX Rearmed — a fonte de verdade do
/// core no boot; o SAVE_RAM é espelho e NÃO sobrevive à sessão.
pub(super) const MC1_SHARED_FILE: &str = "pcsx-card1.mcd";

/// Os `.mcr` da pasta, ordenados — a fonte das duas vistas da biblioteca.
pub(super) fn list_cards(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("mcr"))
                .unwrap_or(false)
        })
        .collect()
}

/// O estado da tela dos memory cards: a lista em ordem, o card em destaque
/// e se está pedindo a confirmação de apagar.
#[derive(Debug, Default)]
pub(super) struct CardsScreen {
    pub(super) list: Vec<PathBuf>,
    pub(super) selected: usize,
    pub(super) confirm_delete: bool,
}

impl CardsScreen {
    pub(super) fn selected_path(&self) -> Option<&PathBuf> {
        self.list.get(self.selected)
    }

    /// Relê a pasta e manda para a TV. `focus` põe o destaque naquele card
    /// (o recém-criado, o renomeado, o encaixado); sem ele o destaque fica
    /// onde estava, dentro da lista.
    pub(super) fn show(
        &mut self,
        cab: &mut Cabinet,
        dir: &Path,
        seated: Option<&Path>,
        focus: Option<&Path>,
    ) {
        cab.set_cards(self.reload(dir, seated, focus));
    }

    pub(super) fn reload(
        &mut self,
        dir: &Path,
        seated: Option<&Path>,
        focus: Option<&Path>,
    ) -> CardsView {
        self.list = list_cards(dir);
        self.list.sort();
        let at = |p: &Path| self.list.iter().position(|c| c == p);
        if let Some(i) = focus.and_then(at) {
            self.selected = i;
        }
        self.selected = self.selected.min(self.list.len().saturating_sub(1));
        CardsView {
            cards: self.list.iter().map(|p| card_entry(p)).collect(),
            selected: self.selected,
            seated: seated.and_then(at),
            confirm_delete: self.confirm_delete,
        }
    }
}

/// Um card da pasta como a tela o mostra.
fn card_entry(path: &Path) -> CardEntry {
    let name = crate::memcard::card_name(Some(path)).unwrap_or_default();
    let Some(info) = crate::memcard::inspect(path) else {
        return CardEntry {
            name,
            ..CardEntry::default()
        };
    };
    CardEntry {
        name,
        valid: true,
        used: info
            .saves
            .iter()
            .flat_map(|s| s.blocks.iter().copied())
            .collect(),
        saves: info
            .saves
            .into_iter()
            .map(|s| {
                let blocks = crate::memcard::blocks_label(&s.blocks);
                CardSaveRow {
                    detail: if s.product.is_empty() || s.product == s.title {
                        blocks
                    } else {
                        format!("{}, {blocks}", s.product)
                    },
                    title: s.title,
                    icon: s.icon,
                }
            })
            .collect(),
    }
}

// --- core em thread própria (plano revision: "faca tudo") ------------------
//
// O core bloqueia: boot, troca BIOS→jogo e FMV pesada seguram
// `core.run()` por centenas de ms — e com o loop sequencial, nada era
// redesenhado (quadro congelado, disco parado). O worker dono do core
// responde a comandos; a interface continua desenhando a 60 fps o último
// quadro recebido, com o disco girando por relógio.

/// Encaixa `path` num slot de memory card (`mem_id` 0 = slot 1, 1 = slot 2
/// no libretro): o conteúdo vira a memória da sessão e o flush passa a
/// apontar para o arquivo. Card sem arquivo ainda nasce do core na próxima
/// materialização.
pub(super) fn seat_card(
    tx: &std::sync::mpsc::Sender<CoreCmd>,
    current: &mut Option<PathBuf>,
    path: PathBuf,
) {
    // Modo Libretro: o card entra pela MEMÓRIA (WriteMem no SAVE_RAM).
    // Com o console desligado o core está só pausado — o conteúdo fica na
    // memória até o power-on. Com LIGADO, o caminho do modal usa ReseedCards
    // (WriteMem em sessão é sobrescrito pelo core — probe). A persistência
    // no arquivo do card é do flush/saída, não daqui.
    match fs::read(&path) {
        Ok(bytes) => {
            let n = bytes.len();
            let _ = tx.send(CoreCmd::WriteMem {
                id: MEMORY_SAVE_RAM,
                bytes,
            });
            log::info!("card: {} no SAVE_RAM ({n} bytes)", path.display());
        }
        Err(e) => {
            log::info!(
                "card: {} ainda não existe ({e}) — o core formata",
                path.display()
            );
        }
    }
    *current = Some(path);
}
