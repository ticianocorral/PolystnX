//! O caderno aberto sobre o jogo escurecido: anotações na página da
//! esquerda, prints na da direita. Chapado, numa área de 828×650.

use super::kit::*;
use super::ui_font::Ui;
use super::*;
use crate::tr;

const PAPER: Rgb = hex(0xf3ecda);
const DARK: Rgb = hex(0x3b342a);
const RED: Rgb = hex(0xc0281b);
const INK: Rgb = hex(0x2c261e);
const SOFT: Rgb = hex(0x8a7f68);
const RULE: Rgb = hex(0xd6cdb6);
const PEN_BLUE: Rgb = hex(0x233a7a);
const PITCH: f32 = 28.0;

/// O livro, o meio dele e as margens das páginas.
const BOOK: Box4 = (44.0, 46.0, 740.0, 520.0);
const FOLD_X: f32 = BOOK.0 + 370.0;
const TOP: f32 = BOOK.1 + 30.0;
const BOTTOM: f32 = BOOK.1 + BOOK.3 - 22.0;
const PAGE_W: f32 = 308.0;

/// Um botão do caderno: apagado, normal (contorno de tinta) ou cheio (o
/// "Desafixar" de algo fixado e o "Salvar").
#[derive(Clone, Copy, PartialEq)]
enum Ink {
    Off,
    On,
    Full,
}

fn on(yes: bool) -> Ink {
    if yes {
        Ink::On
    } else {
        Ink::Off
    }
}

/// Os botões do pé de uma página: 30 de altura, 8 entre eles, quebrando de
/// linha quando não cabem; o bloco termina em [`BOTTOM`]. Devolve o topo.
fn page_buttons(
    p: &mut Pen,
    x: f32,
    btns: &[(PanelButton, &str, Ink)],
    out: &mut Vec<(PanelButton, Rect)>,
) -> f32 {
    const H: f32 = 30.0;
    const GAP: f32 = 8.0;
    let st = Ui::new(12.0, INK).semi();
    let mut at: Vec<(f32, usize, f32)> = Vec::new();
    let (mut bx, mut row) = (0.0, 0usize);
    for (_, label, _) in btns {
        let bw = p.measure(st, label) + 18.0;
        if bx > 0.0 && bx + bw > PAGE_W + 0.5 {
            bx = 0.0;
            row += 1;
        }
        at.push((bx, row, bw));
        bx += bw + GAP;
    }
    let top = BOTTOM - (row + 1) as f32 * H - row as f32 * GAP;
    for ((kind, label, ink), (bx, row, bw)) in btns.iter().zip(at) {
        let b = (x + bx, top + row as f32 * (H + GAP), bw, H);
        let (edge, fill, text) = match ink {
            Ink::Off => (hex(0xc8bea6), PAPER, hex(0xa99f88)),
            Ink::On => (DARK, PAPER, INK),
            Ink::Full => (DARK, DARK, PAPER),
        };
        p.border(b, 6.0, 1.5, edge, fill);
        let st = Ui { color: text, ..st };
        p.center(b.0 + bw / 2.0, b.1 + H / 2.0, st, label);
        // Apagado não age: nem entra na lista de cliques.
        if *ink != Ink::Off {
            out.push((*kind, p.hit(b)));
        }
    }
    top
}

/// O alfinete vermelho, com o brilho em cima à esquerda.
fn red_pin(p: &mut Pen, x: f32, y: f32) {
    p.shadow((x, y, 16.0, 16.0), 8.0, 2.0, 3.0, 18);
    p.disc(x + 8.0, y + 8.0, 8.0, RED);
    p.disc(x + 7.2, y + 7.2, 5.2, hex(0xe85a4c));
    p.disc(x + 6.3, y + 6.3, 2.8, hex(0xff7a6b));
}

/// O papel pautado na caixa `b`, com o texto à caneta azul. Uma
/// nota maior que a página mostra o começo — ou o fim, ao escrever.
fn ruled(p: &mut Pen, b: Box4, text: &str, c: Rgb, tail: bool) {
    let (x, top, w, h) = b;
    let rows = (h / PITCH).floor().max(1.0) as usize;
    for i in 0..rows {
        p.rule(x, top + 23.0 + PITCH * i as f32, w, RULE);
    }
    let st = Ui::new(17.0, c).italic();
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let wrapped = p.wrap(st, para, w);
        if wrapped.is_empty() {
            lines.push(String::new());
        }
        lines.extend(wrapped);
    }
    if lines.len() > rows {
        if tail {
            lines.drain(..lines.len() - rows);
        } else {
            lines.truncate(rows);
            if let Some(last) = lines.last_mut() {
                *last = p.ellipsize(st, &format!("{last}…"), w);
            }
        }
    }
    for (i, line) in lines.iter().enumerate() {
        p.mid(x, top + PITCH * i as f32 + 14.0, st, line);
    }
}

/// O rótulo em versal de uma página, com o carimbo FIXADO ao lado.
fn page_caption(p: &mut Pen, x: f32, y: f32, text: &str, pinned: bool) {
    let st = Ui::new(11.0, SOFT).bold().track(0.16);
    let mid = y + if pinned { 8.5 } else { st.line_h() / 2.0 };
    let w = p.mid(x, mid, st, text);
    if pinned {
        let st = Ui::new(10.0, RED).bold().track(0.14);
        let sw = p.measure(st, tr!("PINNED", "FIXADO")) + 15.0;
        let b = (x + w + 8.0, mid - 8.5, sw, 17.0);
        p.border(b, 4.0, 1.5, RED, PAPER);
        p.center(b.0 + sw / 2.0, mid, st, tr!("PINNED", "FIXADO"));
    }
}

/// O caderno aberto. Devolve os botões.
pub(super) fn draw_pause_book(p: &mut Pen, pause: &PauseNote) -> Vec<(PanelButton, Rect)> {
    let (_, by, _, bh) = BOOK;
    p.shadow(BOOK, 8.0, 24.0, 20.0, 20);
    p.rr(BOOK, 8.0, PAPER);
    // A lombada: as duas páginas escurecem para o meio.
    for i in 0..16 {
        let t = 1.0 - i as f32 / 16.0;
        let a = (64.0 * t * t) as u8;
        p.rra((FOLD_X - 1.0 - i as f32, by, 1.0, bh), 0.0, (0, 0, 0), a);
        p.rra((FOLD_X + i as f32, by, 1.0, bh), 0.0, (0, 0, 0), a);
    }
    let mut buttons = Vec::new();
    left_page(p, pause, &mut buttons);
    right_page(p, pause, &mut buttons);
    if pause.draft.is_none() {
        let back = p.accent(
            (289.0, 586.0, 250.0, 40.0),
            tr!("Back to game", "Voltar ao jogo"),
            "B",
        );
        buttons.push((PanelButton::PauseContinue, back));
    }
    buttons
}

fn left_page(p: &mut Pen, pause: &PauseNote, buttons: &mut Vec<(PanelButton, Rect)>) {
    let x = BOOK.0 + 34.0;
    let st = Ui::new(26.0, INK).semi().italic();
    let title = p.ellipsize(st, &pause.title, PAGE_W - 24.0);
    p.text(x, TOP, st, &title);
    let cap_y = TOP + 44.0;
    let count = Ui::new(12.0, SOFT);
    let count_h = count.line_h();

    if let Some(draft) = &pause.draft {
        // "editando anotação (deixe vazio…)": o rótulo em versal e a
        // explicação embaixo.
        let (head, hint) = pause
            .draft_heading
            .split_once(" (")
            .map(|(h, t)| (h, t.trim_end_matches(')')))
            .unwrap_or((&pause.draft_heading, ""));
        page_caption(p, x, cap_y, &head.to_uppercase(), false);
        let mut top = cap_y + 16.0;
        for line in p.wrap(count.italic(), hint, PAGE_W) {
            p.text(x, top, count.italic(), &line);
            top += count_h;
        }
        let btns = [
            (
                PanelButton::PauseDraftSave,
                tr!("Save", "Salvar"),
                Ink::Full,
            ),
            (
                PanelButton::PauseDraftCancel,
                tr!("Cancel", "Cancelar"),
                Ink::On,
            ),
        ];
        let foot = page_buttons(p, x, &btns, buttons) - 6.0 - count_h;
        let n = format!("{} / {}", draft.chars().count(), pause.draft_limit);
        p.text(x, foot, count, &n);
        let top = top + 10.0;
        let paper = (x, top, PAGE_W, foot - 14.0 - top);
        ruled(p, paper, &format!("{draft}_"), PEN_BLUE, true);
        return;
    }

    let pinned = pause.text_pinned;
    let content = pause.text_content.as_deref();
    let has = content.is_some();
    if pinned {
        red_pin(p, FOLD_X - 42.0, BOOK.1 + 26.0);
    }
    page_caption(p, x, cap_y, tr!("NOTES", "ANOTAÇÕES"), pinned);
    let next = pause.text_page + 1 < pause.captures;
    let write = if has {
        tr!("Edit", "Editar")
    } else {
        tr!("Write", "Escrever")
    };
    let btns = [
        (
            PanelButton::PauseTextPrev,
            tr!("‹ prev", "‹ anterior"),
            on(pause.text_page > 0),
        ),
        (
            PanelButton::PauseTextNext,
            tr!("next ›", "próxima ›"),
            on(next),
        ),
        (PanelButton::PauseWrite, write, on(!pinned)),
        pin_button(PanelButton::PauseTextPin, pinned, has),
        (
            PanelButton::PauseTextDelete,
            tr!("Delete", "Apagar"),
            on(has && !pinned),
        ),
    ];
    let foot = page_buttons(p, x, &btns, buttons) - 6.0 - count_h;
    let n = format!("{} / {}", pause.text_page + 1, pause.captures.max(1));
    p.text(x, foot, count, &n);
    let (text, c) = match content {
        Some(t) => (t, PEN_BLUE),
        None => (tr!("empty slot", "slot vazio"), SOFT),
    };
    let top = cap_y + if pinned { 27.0 } else { 24.0 };
    ruled(p, (x, top, PAGE_W, foot - 14.0 - top), text, c, false);
}

fn pin_button(kind: PanelButton, pinned: bool, has: bool) -> (PanelButton, &'static str, Ink) {
    if pinned {
        (kind, tr!("Unpin", "Desafixar"), Ink::Full)
    } else {
        (kind, tr!("Pin", "Fixar"), on(has))
    }
}

fn right_page(p: &mut Pen, pause: &PauseNote, buttons: &mut Vec<(PanelButton, Rect)>) {
    const TILT: f32 = 2.0;
    let x = FOLD_X + 28.0;
    page_caption(p, x, TOP, tr!("SCREENSHOTS", "PRINTS"), pause.pinned);

    // A polaroide: 10 de borda, 34 embaixo.
    let (pw, ph) = (290.0, 244.0);
    let (px, py) = (x + (PAGE_W - pw) / 2.0, TOP + 36.0);
    let c = (px + pw / 2.0, py + ph / 2.0);
    let turn = |x: f32, y: f32| Pen::rot_rect((x, y, 0.0, 0.0), c, TILT)[0];
    for i in 0..6 {
        let e = (6 - i) as f32 * 1.6;
        let b = (px - e, py + 6.0 - e, pw + 2.0 * e, ph + 2.0 * e);
        p.quad(Pen::rot_rect(b, c, TILT), (0, 0, 0), 14);
    }
    let sheet = Pen::rot_rect((px, py, pw, ph), c, TILT);
    p.quad(sheet, (255, 255, 255), 255);
    let (iw, ih) = (270.0, 200.0);
    let q = Pen::rot_rect((px + 10.0, py + 10.0, iw, ih), c, TILT);
    let ic = turn(px + 10.0 + iw / 2.0, py + 10.0 + ih / 2.0);
    let size = pause
        .has_thumb
        .then(|| p.image_size(PAUSE_THUMB_IMG))
        .flatten();
    match size {
        Some((tw, th)) => {
            // O print inteiro, sem corte.
            let s = (iw / tw).min(ih / th);
            p.quad(q, hex(0x15120f), 255);
            p.image_spun(PAUSE_THUMB_IMG, ic.0, ic.1, (tw * s, th * s), TILT);
        }
        None => {
            p.quad(q, hex(0xe2dccc), 255);
            p.center(
                ic.0,
                ic.1,
                Ui::new(15.0, SOFT).italic(),
                tr!("empty slot", "slot vazio"),
            );
        }
    }
    if !pause.slot_label.is_empty() {
        let st = Ui::new(15.0, INK).italic();
        let label = p.ellipsize(st, &pause.slot_label, pw - 24.0);
        let at = turn(px + 12.0, py + ph - 17.0);
        p.mid(at.0, at.1, st, &label);
    }
    if pause.pinned {
        let at = turn(px + pw / 2.0, py + 2.0);
        red_pin(p, at.0 - 8.0, at.1 - 8.0);
    } else {
        // A fita adesiva.
        let at = turn(px + 148.0, py);
        let tape = (at.0 - 30.0, at.1 - 10.0, 60.0, 20.0);
        p.quad(Pen::rot_rect(tape, at, -1.0), hex(0xf0dc8c), 191);
    }

    if pause.draft.is_some() {
        return; // escrevendo: só Salvar e Cancelar agem
    }
    let has = pause.has_thumb;
    let name = if pause.slot_label.is_empty() {
        tr!("Name shot", "Nomear print")
    } else {
        tr!("Rename", "Renomear")
    };
    let next = pause.page + 1 < pause.captures;
    let btns = [
        (
            PanelButton::PauseNotePrev,
            tr!("‹ prev", "‹ anterior"),
            on(pause.page > 0),
        ),
        (
            PanelButton::PauseNoteNext,
            tr!("next ›", "próxima ›"),
            on(next),
        ),
        pin_button(PanelButton::PauseNotePin, pause.pinned, has),
        (PanelButton::PauseNoteName, name, on(has)),
    ];
    let st = Ui::new(12.0, SOFT);
    let foot = page_buttons(p, x, &btns, buttons) - 10.0 - st.line_h();
    let n = format!("slot {} / {}", pause.page + 1, pause.captures.max(1));
    p.text(x, foot, st, &n);
}
