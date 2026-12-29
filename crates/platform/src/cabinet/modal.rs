//! Os diálogos dentro da TV: a escolha de slot (salvar, carregar, print), o
//! campo de nome e a tela dos memory cards. Os cartões são chapados, por cima
//! do vidro, numa área de 828×650; a tela dos cards enche o vidro (846 de
//! largura) e segue a curva dele.

use super::kit::*;
use super::ui_font::Ui;
use super::*;
use crate::tr;

const PAD: f32 = 24.0;
const ROW: f32 = 38.0;
const ROW_GAP: f32 = 6.0;
const COL_GAP: f32 = 10.0;
const BTN: f32 = 38.0;
/// O título com o respiro até as linhas; idem até o pé.
const HEAD: f32 = 34.0;
const FOOT: f32 = 18.0 - ROW_GAP + BTN;
/// O máximo de altura do cartão: longe da curva do tubo.
const MAX_H: f32 = 570.0;
/// A linha acesa: o azul da marca a 22% sobre o cartão.
const LIT: Rgb = hex(0x27303f);

/// Mais de oito linhas vão em duas colunas.
pub(super) fn modal_cols(n: usize) -> usize {
    if n > 8 {
        2
    } else {
        1
    }
}

/// "Slot 3 (vazio)" → ("Slot 3", "vazio"): a observação vai à direita.
fn split_note(label: &str) -> (&str, &str) {
    match label.strip_suffix(')').and_then(|l| l.rsplit_once(" (")) {
        Some((main, note)) => (main, note),
        None => (label, ""),
    }
}

/// Quantas linhas aparecem e a partir de qual.
fn page(modal: &ModalInfo, per_col: usize) -> (usize, usize) {
    let room = MAX_H - PAD * 2.0 - HEAD - FOOT;
    let visible = per_col.min((room / (ROW + ROW_GAP)) as usize);
    let mut first = modal.scroll.min(per_col - visible);
    if let Some(cursor) = modal.cursor {
        // O destaque do controle manda: rola até ele aparecer.
        let line = cursor % per_col;
        first = first.clamp((line + 1).saturating_sub(visible), line);
    }
    (visible, first)
}

/// O cartão no meio da área; devolve o canto do miolo.
fn card(p: &mut Pen, cw: f32, ch: f32) -> (f32, f32) {
    let (x, y) = ((FLAT_W - cw) / 2.0, (FLAT_H - ch) / 2.0);
    p.shadow((x, y, cw, ch), 14.0, 24.0, 14.0, 20);
    p.border((x, y, cw, ch), 14.0, 1.0, hex(0x3a3631), hex(0x1c1a17));
    (x + PAD, y + PAD)
}

fn heading(p: &mut Pen, x: f32, y: f32, w: f32, text: &str) {
    let st = Ui::new(12.0, BLUE_TEXT).semi().track(0.16);
    let text = p.ellipsize(st, &text.to_uppercase(), w);
    p.text(x, y, st, &text);
}

/// Um botão do pé, do tamanho do rótulo e encostado à direita em `right`,
/// com a tecla do controle antes do nome. Devolve o clique e onde começa.
fn foot_button(
    p: &mut Pen,
    right: f32,
    y: f32,
    key: &str,
    label: &str,
    accent: bool,
) -> (Rect, f32) {
    let st = if accent {
        Ui::new(14.0, hex(0xf3f7ff)).semi()
    } else {
        Ui::new(14.0, TEXT)
    };
    let cap = if key.is_empty() { 0.0 } else { 28.0 };
    let w = 32.0 + cap + p.measure(st, label);
    let x = right - w;
    let b = (x, y, w, BTN);
    let hit = if accent {
        p.accent(b, "", "")
    } else {
        p.soft(b, "", "", true)
    };
    let mid = y + BTN / 2.0;
    if !key.is_empty() {
        p.keycap(x + 16.0, mid, key);
    }
    p.mid(x + 16.0 + cap, mid, st, label);
    (hit, x)
}

/// O cartão do diálogo aberto. Devolve os botões.
pub(super) fn draw_modal(p: &mut Pen, modal: &ModalInfo) -> Vec<(PanelButton, Rect)> {
    if modal.draft.is_some() {
        return draw_name_step(p, modal);
    }
    let mut buttons = Vec::new();
    let cols = modal_cols(modal.rows.len());
    let per_col = modal.rows.len().div_ceil(cols).max(1);
    let (visible, first) = page(modal, per_col);
    let cw = if cols == 2 { 580.0 } else { 400.0 };
    let ch = PAD * 2.0 + HEAD + visible as f32 * (ROW + ROW_GAP) + FOOT;
    let (x, top) = card(p, cw, ch);
    let inner = cw - PAD * 2.0;
    heading(p, x, top, inner, &modal.title);

    let col_w = (inner - COL_GAP * (cols - 1) as f32) / cols as f32;
    for (i, row) in modal.rows.iter().enumerate() {
        let line = i % per_col;
        if line < first || line >= first + visible {
            continue; // fora da página
        }
        let rx = x + (i / per_col) as f32 * (col_w + COL_GAP);
        let ry = top + HEAD + (line - first) as f32 * (ROW + ROW_GAP);
        let b = (rx, ry, col_w, ROW);
        if modal.cursor == Some(i) {
            p.border(b, 10.0, 1.0, BLUE, LIT);
        } else {
            p.border(b, 10.0, 1.0, TILE_EDGE, hex(0x23201d));
        }
        let mid = ry + ROW / 2.0;
        let (main, note) = split_note(&row.label);
        let (ink, note_ink) = if row.enabled {
            (TEXT, LABEL)
        } else {
            (OFF, OFF)
        };
        let mut room = col_w - 28.0;
        if !note.is_empty() {
            room -= 10.0 + p.right(rx + col_w - 14.0, mid, Ui::new(12.0, note_ink), note);
        }
        let st = Ui::new(14.0, ink);
        let main = p.ellipsize(st, main, room);
        p.mid(rx + 14.0, mid, st, &main);
        if row.enabled {
            buttons.push((PanelButton::ModalSlot(i as u16), p.hit(b)));
        }
    }

    let fy = top + ch - PAD * 2.0 - BTN;
    let (cancel, _) = foot_button(p, x + inner, fy, "B", tr!("Cancel", "Cancelar"), false);
    buttons.push((PanelButton::ModalCancel, cancel));
    if visible < per_col {
        // Lista maior que o cartão: as setas de rolagem no pé, à esquerda.
        let up = scroll_key(p, x, fy, -1.0);
        let down = scroll_key(p, x + 52.0, fy, 1.0);
        buttons.push((PanelButton::ModalScrollUp, up));
        buttons.push((PanelButton::ModalScrollDown, down));
    } else if modal.cursor.is_some() {
        p.hints(x, fy + BTN / 2.0, &[(&["A"], tr!("choose", "escolher"))]);
    }
    buttons
}

/// Um botão quadrado com uma seta para cima (-1) ou para baixo (1).
fn scroll_key(p: &mut Pen, x: f32, y: f32, dir: f32) -> Rect {
    let r = p.soft((x, y, 44.0, BTN), "", "", true);
    let (cx, cy) = (x + 22.0, y + BTN / 2.0);
    let chevron = vec![
        (cx - 5.0, cy - 2.5 * dir),
        (cx, cy + 2.5 * dir),
        (cx + 5.0, cy - 2.5 * dir),
    ];
    p.stroke(&[chevron], 2.0, TEXT);
    r
}

/// O campo de nome (print ou memory card), com Salvar e Cancelar.
fn draw_name_step(p: &mut Pen, modal: &ModalInfo) -> Vec<(PanelButton, Rect)> {
    const FIELD: f32 = 46.0;
    let draft = modal.draft.as_deref().unwrap_or("");
    let cw = 480.0;
    let ch = PAD * 2.0 + HEAD + FIELD + 18.0 + BTN;
    let (x, top) = card(p, cw, ch);
    let inner = cw - PAD * 2.0;
    heading(p, x, top, inner, &modal.draft_heading);

    let y = top + HEAD;
    p.border((x, y, inner, FIELD), 10.0, 1.5, BLUE, hex(0x0c0b0a));
    let mid = y + FIELD / 2.0;
    let count = format!("{}/{}", draft.chars().count(), modal.draft_limit);
    let count_w = p.right(x + inner - 14.0, mid, Ui::new(12.0, LABEL), &count);
    // Nome comprido: o fim, onde se digita, fica sempre à vista.
    let st = Ui::new(16.0, TEXT);
    let room = inner - 42.0 - count_w;
    let mut shown = draft;
    while !shown.is_empty() && p.measure(st, shown) > room {
        let mut cs = shown.chars();
        cs.next();
        shown = cs.as_str();
    }
    let tw = p.mid(x + 14.0, mid, st, shown);
    p.rr((x + 16.0 + tw, mid - 10.0, 2.0, 20.0), 0.0, BLUE_TEXT);

    let fy = y + FIELD + 18.0;
    let (confirm, left) = foot_button(p, x + inner, fy, "", tr!("Save", "Salvar"), true);
    let (cancel, _) = foot_button(p, left - 10.0, fy, "", tr!("Cancel", "Cancelar"), false);
    vec![
        (PanelButton::ModalConfirm, confirm),
        (PanelButton::ModalCancel, cancel),
    ]
}

/// Quantos cards a lista mostra de uma vez.
const CARD_ROWS: usize = 5;

/// O primeiro card visível, com o escolhido sempre à vista.
fn first_card(selected: usize, n: usize) -> usize {
    let max = n.saturating_sub(CARD_ROWS);
    selected.saturating_sub(CARD_ROWS - 1).min(max)
}

/// A tela dos memory cards: a biblioteca à esquerda, os 15 blocos do card
/// escolhido e o que dá para fazer com ele à direita.
pub(super) fn draw_cards(p: &mut Pen, v: &CardsView) -> Vec<(PanelButton, Rect)> {
    let h = p.height();
    p.rr((0.0, 0.0, GLASS_W, h), 0.0, hex(0x15120f));
    let mut buttons = Vec::new();
    let st = Ui::new(12.0, CAPTION).semi().track(0.16);
    p.text(65.0, 34.0, st, "MEMORY CARD");
    let title = if v.cards.is_empty() {
        tr!("no cards yet", "nenhum card ainda")
    } else {
        tr!("choose the card", "escolha o card")
    };
    p.text(65.0, 52.5, Ui::new(28.0, INK).bold(), title);

    let n = v.cards.len();
    let first = first_card(v.selected, n);
    if n > CARD_ROWS {
        let up = scroll_key(p, 268.0, 74.0, -1.0);
        let down = scroll_key(p, 320.0, 74.0, 1.0);
        buttons.push((PanelButton::ModalScrollUp, up));
        buttons.push((PanelButton::ModalScrollDown, down));
    }
    let mut y = 128.0;
    for (i, c) in v.cards.iter().enumerate().skip(first).take(CARD_ROWS) {
        let b = (58.0, y, 318.0, 62.0);
        if i == v.selected {
            p.rra(b, 9.0, BLUE, 56);
        }
        // O card em miniatura.
        p.grad(
            (70.0, y + 11.0, 32.0, 40.0),
            4.0,
            hex(0xa5a196),
            hex(0x6d695f),
        );
        p.rr((75.0, y + 20.0, 22.0, 26.0), 1.0, hex(0xece6d6));
        let st = Ui::new(15.0, INK).semi();
        let seated = v.seated == Some(i);
        let room = if seated { 170.0 } else { 250.0 };
        let name = p.ellipsize(st, &c.name, room);
        p.mid(115.0, y + 22.0, st, &name);
        p.mid(115.0, y + 41.0, Ui::new(12.5, hex(0xb8b1a6)), &c.note());
        if seated {
            let st = Ui::new(11.0, LED_GREEN).semi();
            p.right(364.0, y + 22.0, st, tr!("in the console", "no console"));
        }
        buttons.push((PanelButton::ModalSlot(i as u16), p.hit(b)));
        y += 66.0;
    }
    let new = (58.0, y + if n > 0 { 4.0 } else { 0.0 }, 318.0, 46.0);
    p.border(new, 9.0, 1.0, hex(0x57514a), hex(0x15120f));
    // O contorno tracejado: a mesma borda com falhas.
    let mut dx = 12.0;
    while dx < 306.0 {
        for ey in [new.1 - 0.5, new.1 + 45.0] {
            p.rr((new.0 + dx, ey, 4.0, 1.8), 0.0, hex(0x15120f));
        }
        dx += 9.0;
    }
    let st = Ui::new(14.0, hex(0xd3cdc4));
    p.center(
        217.0,
        new.1 + 23.0,
        st,
        tr!("Create an empty card", "Criar card vazio"),
    );
    buttons.push((PanelButton::CardNew, p.hit(new)));

    if let Some(c) = v.cards.get(v.selected) {
        draw_card_detail(p, v, c, &mut buttons);
    }
    let mut hints: Vec<(&[&str], &str)> = Vec::new();
    if n > 1 {
        hints.push((&["↕"], "card"));
    }
    if v.confirm_delete {
        hints.push((&["B"], tr!("cancel", "cancelar")));
        let back = centered_hints(p, h - 50.0, &hints).pop();
        buttons.extend(back.map(|r| (PanelButton::ModalCancel, r)));
        return buttons;
    }
    if n > 0 {
        let use_ = if v.seated == Some(v.selected) {
            tr!("eject", "ejetar")
        } else {
            tr!("use", "usar")
        };
        hints.push((&["A"], use_));
    }
    hints.push((&["B"], tr!("back to the game", "voltar ao jogo")));
    let back = centered_hints(p, h - 50.0, &hints).pop();
    buttons.extend(back.map(|r| (PanelButton::ModalCancel, r)));
    buttons
}

/// A grade de blocos, os saves e as ações do card escolhido.
fn draw_card_detail(
    p: &mut Pen,
    v: &CardsView,
    c: &CardEntry,
    buttons: &mut Vec<(PanelButton, Rect)>,
) {
    let x = 410.0;
    const CELL: f32 = 52.4;
    for i in 0..15usize {
        let b = (
            x + (i % 5) as f32 * (CELL + 7.0),
            128.0 + (i / 5) as f32 * (CELL + 7.0),
            CELL,
            CELL,
        );
        let used = c.used.contains(&(i as u8 + 1));
        let (edge, fill, ink) = if used {
            (hex(0x5b8fd8), hex(0x33537f), hex(0xe6effc))
        } else {
            (hex(0x35312b), hex(0x221f1b), CAPTION)
        };
        p.border(b, 6.0, 1.0, edge, fill);
        let st = Ui::new(12.0, ink).semi();
        p.center(b.0 + CELL / 2.0, b.1 + CELL / 2.0, st, &(i + 1).to_string());
    }

    // Os saves: até dois por extenso, o resto na contagem.
    let mut y = 128.0 + 3.0 * (CELL + 7.0) + 7.0;
    if c.saves.is_empty() {
        let text = if c.valid {
            tr!("Empty card", "Card vazio")
        } else {
            tr!(
                "This file is not a valid memory card",
                "Este arquivo não é um memory card válido"
            )
        };
        p.text(x, y + 4.0, Ui::new(14.0, hex(0xb8b1a6)), text);
    }
    let shown = if c.saves.len() > 2 { 1 } else { c.saves.len() };
    for (i, s) in c.saves.iter().take(shown).enumerate() {
        let icon = CARD_ICON_IMG - i as u64;
        let mut tx = x;
        if s.icon.is_some() && p.image(icon, (x, y + 2.0, 32.0, 32.0)).is_some() {
            tx += 42.0;
        }
        let st = Ui::new(14.0, hex(0xe8e3db));
        let title = p.ellipsize(st, &s.title, 776.0 - tx);
        p.mid(tx, y + 10.0, st, &title);
        p.mid(tx, y + 28.0, Ui::new(12.5, hex(0xb8b1a6)), &s.detail);
        y += 40.0;
    }
    if c.saves.len() > shown {
        let more = tr!(
            format!("and {} more saves", c.saves.len() - shown),
            format!("e mais {} saves", c.saves.len() - shown)
        );
        p.mid(x, y + 10.0, Ui::new(12.5, hex(0xb8b1a6)), &more);
    }

    let y = 408.0;
    let main = (x, y, 366.0, 46.0);
    let half = 179.0;
    if v.confirm_delete {
        let st = Ui::new(14.0, hex(0xe8e3db));
        let ask = tr!(
            format!("Delete \"{}\" and its saves?", c.name),
            format!("Apagar \"{}\" e os saves dele?", c.name)
        );
        let ask = p.ellipsize(st, &ask, 366.0);
        p.mid(x, y + 14.0, st, &ask);
        let st = Ui::new(12.5, hex(0xb8b1a6));
        p.mid(
            x,
            y + 34.0,
            st,
            tr!("This cannot be undone.", "Não dá para desfazer."),
        );
        let r = p.soft(
            (x, y + 60.0, half, 40.0),
            tr!("Cancel", "Cancelar"),
            "",
            true,
        );
        buttons.push((PanelButton::CardDeleteCancel, r));
        let b = (x + half + 8.0, y + 60.0, half, 40.0);
        p.border(b, 10.0, 1.0, hex(0xc23a32), hex(0x3a1c19));
        let st = Ui::new(14.0, hex(0xffb4ab)).semi();
        p.center(b.0 + half / 2.0, b.1 + 20.0, st, tr!("Delete", "Apagar"));
        buttons.push((PanelButton::CardDeleteConfirm, p.hit(b)));
        return;
    }
    let seated = v.seated == Some(v.selected);
    let r = if seated {
        p.soft(
            main,
            tr!("Eject from the console", "Ejetar do console"),
            "A",
            true,
        )
    } else if c.valid {
        p.accent(main, tr!("Use in this console", "Usar neste console"), "A")
    } else {
        p.soft(
            main,
            tr!("Use in this console", "Usar neste console"),
            "",
            false,
        )
    };
    if seated || c.valid {
        buttons.push((PanelButton::CardUse, r));
    }
    let r = p.soft(
        (x, y + 60.0, half, 40.0),
        tr!("Rename", "Renomear"),
        "",
        true,
    );
    buttons.push((PanelButton::CardRename, r));
    let r = p.soft(
        (x + half + 8.0, y + 60.0, half, 40.0),
        tr!("Delete", "Apagar"),
        "",
        true,
    );
    buttons.push((PanelButton::CardDelete, r));
}

/// As dicas de botão centradas no pé do vidro.
pub(super) fn centered_hints(p: &mut Pen, mid: f32, items: &[(&[&str], &str)]) -> Vec<Rect> {
    let w = p.hints_w(items);
    p.hints((GLASS_W - w) / 2.0, mid, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(n: usize, cursor: Option<usize>) -> ModalInfo {
        ModalInfo {
            rows: (0..n)
                .map(|i| ModalRow {
                    label: i.to_string(),
                    enabled: true,
                })
                .collect(),
            cursor,
            ..ModalInfo::default()
        }
    }

    #[test]
    fn save_and_print_slots_fit_without_scrolling() {
        for n in [9usize, 10, 15] {
            let per_col = n.div_ceil(modal_cols(n));
            assert_eq!(page(&info(n, None), per_col), (per_col, 0));
        }
    }

    #[test]
    fn a_long_list_scrolls_to_the_highlight() {
        let per_col = 40usize.div_ceil(modal_cols(40));
        let (visible, _) = page(&info(40, None), per_col);
        assert!(visible < per_col);
        let (_, first) = page(&info(40, Some(19)), per_col);
        assert_eq!(first + visible, per_col);
    }

    #[test]
    fn the_note_is_split_from_the_label() {
        assert_eq!(split_note("Slot 3 (vazio)"), ("Slot 3", "vazio"));
        assert_eq!(split_note("Slot 3"), ("Slot 3", ""));
    }

    #[test]
    fn the_chosen_card_is_always_on_the_list() {
        for n in 1..12 {
            for sel in 0..n {
                let first = first_card(sel, n);
                assert!((first..first + CARD_ROWS).contains(&sel));
            }
        }
    }
}
