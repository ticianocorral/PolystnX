//! Runner: notes (extraído de `runner/mod.rs`, sem mudança de comportamento).

use super::*;
use polystnx_platform::tr;

/// Fixed note slots per game (plan revision, replacing an open-ended
/// timestamped list): a screenshot into the notebook always lands in one of
/// these, chosen by the player, same shape as the save-state slots.
pub(super) const NOTE_SLOTS: u8 = 15;
/// Max characters a slot's caption may hold — short, it's a label, not a
/// page (contrast `NOTE_CHAR_LIMIT` for the free-text notebook page).
pub(super) const SLOT_NAME_LIMIT: usize = 40;

/// Which of three things the app's one text editor is currently editing
/// (plan revision) — they share all the input-polling plumbing, just write
/// to a different place, have a different character limit, and (for
/// `PrintName`) render in the modal instead of the notebook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteEdit {
    None,
    /// Editing the notebook's currently-shown text-note slot (plan
    /// revision — used to always append a fresh, blank page to an
    /// unbounded, unreadable log; now edits whichever of the 15 slots the
    /// left page is showing, pre-filled with its saved content). Saving an
    /// empty draft deletes the slot instead of writing one.
    Text,
    /// Renaming the notebook's currently-shown print slot's caption (from
    /// "Nomear print" on the notebook's right page).
    SlotName,
    /// Naming the print just captured into this slot (plan revision — the
    /// Printscreen modal's second step): unlike `SlotName`, committing this
    /// one also writes `runner::print_capture`'s image to disk for the first
    /// time — the capture and the name land together.
    PrintName(u8),
    /// Renomear um memory card (o alvo vive em `card_rename`) — commit
    /// renomeia o `.mcr` na biblioteca.
    CardRename,
}

impl NoteEdit {
    pub(super) fn limit(self) -> usize {
        match self {
            NoteEdit::None => 0,
            NoteEdit::Text => NOTE_CHAR_LIMIT,
            NoteEdit::SlotName | NoteEdit::PrintName(_) | NoteEdit::CardRename => SLOT_NAME_LIMIT,
        }
    }

    /// O campo fica no diálogo (e não no caderno).
    pub(super) fn in_modal(self) -> bool {
        matches!(self, NoteEdit::PrintName(_) | NoteEdit::CardRename)
    }

    pub(super) fn heading(self) -> &'static str {
        match self {
            NoteEdit::None => "",
            NoteEdit::Text => tr!(
                "editing the note (leave it empty to delete)",
                "editando anotação (deixe vazio para apagar)"
            ),
            NoteEdit::SlotName => tr!("screenshot name", "nome do print"),
            NoteEdit::PrintName(_) => tr!("screenshot name (optional)", "nome do print (opcional)"),
            NoteEdit::CardRename => tr!("rename the memory card", "renomear memory card"),
        }
    }
}

/// A save/load-state or print slot picker — mutually exclusive with `paused` (the notebook has no
/// slot-picking of its own any more) and gates gameplay stepping
/// the same way `paused` does, so the frozen frame behind the dialog doesn't
/// keep moving while a choice is pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Modal {
    None,
    SaveSlot,
    LoadSlot,
    /// Picking which of the 15 note slots to save the just-grabbed print
    /// into — see `runner::print_capture`.
    PrintSlot,
    /// A tela dos memory cards (ver `CardsScreen`).
    Cards,
    /// O Menu do jogo, aberto por Select+Start (ver `game_menu`).
    GameMenu,
}

/// One note slot's protection/caption (plan revision) — everything defaults
/// to "untouched" (not pinned, no caption) for a slot nobody's set either on.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct SlotMeta {
    #[serde(default)]
    pub(super) pinned: bool,
    #[serde(default)]
    pub(super) label: String,
}

/// `notes_dir/<title>/slots.json`'s shape: which of the 15 photo slots and
/// which of the 15 text-note slots (plan revision — the two are numbered
/// independently, slot 3's photo and slot 3's text share nothing but a
/// number) are pinned or captioned. Absent entries mean the default
/// (`SlotMeta::default()`) — most slots never need a real entry.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct NotesMeta {
    #[serde(default)]
    pub(super) slots: std::collections::BTreeMap<u8, SlotMeta>,
    #[serde(default)]
    pub(super) text_slots: std::collections::BTreeMap<u8, SlotMeta>,
}

impl NotesMeta {
    pub(super) fn slot(&self, slot: u8) -> SlotMeta {
        self.slots.get(&slot).cloned().unwrap_or_default()
    }

    /// Os slots de print fixados, em ordem.
    pub(super) fn pinned_photos(&self) -> Vec<u8> {
        (1..=NOTE_SLOTS).filter(|&s| self.slot(s).pinned).collect()
    }

    /// Os slots de anotação fixados, em ordem.
    pub(super) fn pinned_texts(&self) -> Vec<u8> {
        (1..=NOTE_SLOTS)
            .filter(|&s| self.text_slot(s).pinned)
            .collect()
    }

    pub(super) fn text_slot(&self, slot: u8) -> SlotMeta {
        self.text_slots.get(&slot).cloned().unwrap_or_default()
    }
}

/// Every one of the 15 slots resists overwrite — Printscreen has nowhere
/// left to put a new capture (plan revision: "avisar quando 15 fixados").
pub(super) fn all_slots_pinned(meta: &NotesMeta) -> bool {
    (1..=NOTE_SLOTS).all(|s| meta.slot(s).pinned)
}

/// Rows for the Printscreen modal's slot-picking step (plan revision): one
/// per note slot, in order, labelled with its number plus whether it's
/// filled/pinned; a pinned slot is disabled, same protection `NoteCapture`
/// used to enforce by auto-redirecting instead.
pub(super) fn print_slot_rows(
    notes_dir: &Path,
    title: &str,
    meta: &NotesMeta,
) -> Vec<(String, bool)> {
    (1..=NOTE_SLOTS)
        .map(|s| {
            let m = meta.slot(s);
            let filled = note_slot_path(notes_dir, title, s).exists();
            let label = if m.pinned {
                tr!(format!("Slot {s} (pinned)"), format!("Slot {s} (fixado)"))
            } else if filled {
                format!("Slot {s}")
            } else {
                tr!(format!("Slot {s} (empty)"), format!("Slot {s} (vazio)"))
            };
            (label, !m.pinned)
        })
        .collect()
}

pub(super) fn notes_meta_path(notes_dir: &Path, title: &str) -> PathBuf {
    note_dir(notes_dir, title).join("slots.json")
}

/// Missing or unreadable is just "nothing pinned or captioned yet", not an
/// error — same tolerant read as the rest of this portable app's sidecars.
pub(super) fn load_notes_meta(notes_dir: &Path, title: &str) -> NotesMeta {
    fs::read_to_string(notes_meta_path(notes_dir, title))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(super) fn save_notes_meta(notes_dir: &Path, title: &str, meta: &NotesMeta) {
    let dir = note_dir(notes_dir, title);
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(s) = serde_json::to_string_pretty(meta) {
        if let Err(e) = polystnx_domain::fsutil::write_atomic(notes_meta_path(notes_dir, title), s)
        {
            log::warn!("saving note slot metadata failed: {e}");
        }
    }
}

/// `notes_dir/<game title>/` — one folder per game, named for a human
/// browsing it rather than the ROM hash (plan revision: readability over
/// rename-proofing, since the player picked this explicitly). Mirrors
/// `game_dir` (`saves/<title>/`) — same sanitizing, same tradeoff.
pub(super) fn note_dir(notes_dir: &Path, title: &str) -> PathBuf {
    notes_dir.join(sanitize_dir_name(title))
}

/// `notes_dir/<title>/01.png` .. `15.png` — 1-indexed to match the slot
/// numbers shown on screen.
pub(super) fn note_slot_path(notes_dir: &Path, title: &str, slot: u8) -> PathBuf {
    note_dir(notes_dir, title).join(format!("{slot:02}.png"))
}

/// `notes_dir/<title>/notas.txt` — the old, pre-revision unbounded
/// free-text append log. Nothing writes here any more (see
/// `note_text_slot_path`, the 15-slot replacement) — this path only still
/// exists so `migrate_legacy_text_notes` can find and split up whatever an
/// earlier version of the app already wrote there.
pub(super) fn legacy_note_text_path(notes_dir: &Path, title: &str) -> PathBuf {
    note_dir(notes_dir, title).join("notas.txt")
}

/// `notes_dir/<title>/01.txt` .. `15.txt` — 1-indexed to match the slot
/// numbers shown on screen, numbered independently of the photo slots
/// (`note_slot_path`) even though they share the same range: a `.png` and
/// a `.txt` never collide, so slot 3's photo and slot 3's text are just two
/// unrelated files that happen to both say "3".
pub(super) fn note_text_slot_path(notes_dir: &Path, title: &str, slot: u8) -> PathBuf {
    note_dir(notes_dir, title).join(format!("{slot:02}.txt"))
}

/// Save the current frame into note `slot` (1..=15), overwriting whatever
/// was there before — same "pick a slot, it replaces what's in it" model as
/// save states.
pub(super) fn save_note_image(
    notes_dir: &Path,
    title: &str,
    slot: u8,
    frame: &EmuFrame,
) -> Result<()> {
    let dir = note_dir(notes_dir, title);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = note_slot_path(notes_dir, title, slot);
    let mut png = std::io::Cursor::new(Vec::new());
    frame_to_rgb8(frame)
        .write_to(&mut png, image::ImageFormat::Png)
        .with_context(|| format!("encoding note image {}", path.display()))?;
    polystnx_domain::fsutil::write_atomic(&path, png.into_inner())
        .with_context(|| format!("saving note image {}", path.display()))
}

/// Text-note `slot`'s saved content (plan revision — one of the 15,
/// mirroring the photo slots), or `None` for an empty slot — a
/// whitespace-only file counts as empty too, same as an empty draft never
/// got saved as one to begin with.
pub(super) fn read_text_slot(notes_dir: &Path, title: &str, slot: u8) -> Option<String> {
    fs::read_to_string(note_text_slot_path(notes_dir, title, slot))
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// Save `text` into note-text `slot` (1..=15), overwriting whatever was
/// there before — same "pick a slot, it replaces what's in it" model
/// `save_note_image` already uses for the photo slots.
pub(super) fn save_text_slot(notes_dir: &Path, title: &str, slot: u8, text: &str) -> Result<()> {
    let dir = note_dir(notes_dir, title);
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = note_text_slot_path(notes_dir, title, slot);
    polystnx_domain::fsutil::write_atomic(&path, text)
        .with_context(|| format!("saving text note {}", path.display()))
}

/// Clear note-text `slot` — a missing file already means "empty", so this
/// is not an error either way.
pub(super) fn delete_text_slot(notes_dir: &Path, title: &str, slot: u8) {
    let _ = fs::remove_file(note_text_slot_path(notes_dir, title, slot));
}

/// One-time upgrade from the old unbounded `notas.txt` append log into the
/// new 15 numbered slots (plan revision — "I wrote something and can't see
/// it again" was a real complaint: the old log had no viewer at all, just
/// a button that always appended a blank page). A no-op the moment any
/// text slot already exists, so a game already using the new format is
/// never re-split or overwritten. Entries in the old log were separated by
/// a blank line (`append_note_text` used to write `"{text}\n\n"`); the
/// first 15 non-empty ones become slots 1..=15, in the order they were
/// written. `notas.txt` itself is left in place afterward rather than
/// deleted — cheap insurance against a bug here losing anyone's notes
/// outright — but nothing reads it again once this has run once.
pub(super) fn migrate_legacy_text_notes(notes_dir: &Path, title: &str) {
    if (1..=NOTE_SLOTS).any(|s| note_text_slot_path(notes_dir, title, s).is_file()) {
        return;
    }
    let Ok(contents) = fs::read_to_string(legacy_note_text_path(notes_dir, title)) else {
        return;
    };
    let pages: Vec<&str> = contents
        .split("\n\n")
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    if pages.is_empty() {
        return;
    }
    let mut migrated = 0;
    for (slot, page) in (1..=NOTE_SLOTS).zip(pages) {
        match save_text_slot(notes_dir, title, slot, page) {
            Ok(()) => migrated += 1,
            Err(e) => log::warn!("migrating legacy note into slot {slot} failed: {e}"),
        }
    }
    log::info!("notas.txt: migrated {migrated} page(s) into numbered text-note slots");
}

/// O que o painel mostra dos fixados: um print e uma anotação de cada vez
/// (o slot aberto, se está fixado, ou o primeiro fixado), com a posição de
/// cada um entre os fixados — com mais de um, as setas do painel trocam.
/// Chamar ao abrir o jogo e a cada mudança de slot, de fixado ou de conteúdo.
pub(super) fn refresh_notes(
    cab: &mut Cabinet,
    notes_dir: &Path,
    title: &str,
    slot: u8,
    text_slot: u8,
    meta: &NotesMeta,
) {
    let (photos, texts) = (meta.pinned_photos(), meta.pinned_texts());
    let photo = shown_pin(&photos, slot);
    let text_pin = shown_pin(&texts, text_slot);
    let thumb = photo.and_then(|s| note_thumb(notes_dir, title, s, 900));
    let text = text_pin.and_then(|s| read_text_slot(notes_dir, title, s));
    let pos = |all: &[u8], s: Option<u8>| {
        let at = s.and_then(|s| all.iter().position(|&p| p == s));
        (at.map_or(1, |i| i + 1), all.len().max(1))
    };
    cab.set_notes(
        thumb.as_ref().map(|(w, h, d)| (*w, *h, d.as_slice())),
        &photo.map(|s| meta.slot(s).label).unwrap_or_default(),
        text.as_deref(),
        pos(&photos, photo),
        pos(&texts, text_pin),
    );
}

/// O fixado à mostra: o slot aberto, se está fixado, ou o primeiro.
fn shown_pin(pinned: &[u8], current: u8) -> Option<u8> {
    pinned
        .iter()
        .copied()
        .find(|&s| s == current)
        .or(pinned.first().copied())
}

/// O fixado depois (ou antes) do que está à mostra, dando a volta.
pub(super) fn cycle_pinned(pinned: &[u8], current: u8, forward: bool) -> Option<u8> {
    let shown = shown_pin(pinned, current)?;
    let n = pinned.len();
    let i = pinned.iter().position(|&s| s == shown)?;
    Some(pinned[if forward { i + 1 } else { i + n - 1 } % n])
}

/// Decode note `slot`'s image if it's filled, `max` pixels on the long
/// side — `None` for an empty slot or a decode failure either way.
pub(super) fn note_thumb(
    notes_dir: &Path,
    title: &str,
    slot: u8,
    max: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let path = note_slot_path(notes_dir, title, slot);
    path.is_file()
        .then(|| decode_art(&path, max))
        .and_then(Result::ok)
}

/// Push note `slot`'s current image, pin state, and caption onto the pause
/// book's right page — the `set_pause_page` call every slot-change (or
/// pin/rename) site needs.
pub(super) fn show_note_slot(
    cab: &mut Cabinet,
    notes_dir: &Path,
    title: &str,
    slot: u8,
    meta: &NotesMeta,
) {
    let thumb = note_thumb(notes_dir, title, slot, 900);
    let m = meta.slot(slot);
    cab.set_pause_page(
        (slot - 1) as usize,
        m.pinned,
        &m.label,
        thumb.as_ref().map(|(w, h, d)| (*w, *h, d.as_slice())),
    );
}

/// Push text-note `slot`'s saved content and pin state onto the pause
/// book's left page (plan revision, mirrors `show_note_slot`) — the
/// `set_pause_text_page` call every slot-change (or pin/write/delete)
/// site needs.
pub(super) fn show_text_slot(
    cab: &mut Cabinet,
    notes_dir: &Path,
    title: &str,
    slot: u8,
    meta: &NotesMeta,
) {
    let content = read_text_slot(notes_dir, title, slot);
    let pinned = meta.text_slot(slot).pinned;
    cab.set_pause_text_page((slot - 1) as usize, pinned, content.as_deref());
}
