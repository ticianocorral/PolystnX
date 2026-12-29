//! O console no painel do jogo: o corpo de plástico claro com o poço do CD,
//! os três botões redondos, a entrada do controle 1 e a do memory card. Medidas do desenho: um bloco de 320×270.

use super::kit::*;
use super::ui_font::Ui;
use super::*;
use crate::tr;

pub(super) const CONSOLE_W: f32 = 320.0;
pub(super) const CONSOLE_H: f32 = 270.0;
/// O centro do poço do CD.
const HUB: (f32, f32) = (160.0, 100.0);

/// Um botão redondo de plástico claro. `down` = afundado.
fn plastic(p: &mut Pen, cx: f32, cy: f32, r: f32, down: bool) {
    let b = (cx - r, cy - r, 2.0 * r, 2.0 * r);
    if !down {
        p.rra((b.0, b.1 + 3.0, b.2, b.3), r, (0, 0, 0), 90);
        p.rra(
            (b.0 - 1.0, b.1 + 2.0, b.2 + 2.0, b.3 + 2.0),
            r,
            (0, 0, 0),
            40,
        );
    }
    if down {
        p.rra((b.0, b.1 + 1.0, b.2, b.3), r, (255, 255, 255), 90);
    }
    p.rr(b, r, hex(0x77736a));
    let i = (b.0 + 1.0, b.1 + 1.0, b.2 - 2.0, b.3 - 2.0);
    if down {
        p.rr(i, r - 1.0, hex(0x8b877d));
        let i = (i.0 + 0.5, i.1 + 2.5, i.2 - 1.0, i.3 - 2.5);
        p.grad(i, r - 2.0, hex(0xa39f95), hex(0xb0aca1));
    } else {
        p.rr(i, r - 1.0, hex(0xe4e1d9));
        let i = (i.0, i.1 + 1.0, i.2, i.3 - 1.0);
        p.grad(i, r - 1.0, hex(0xd0ccc2), hex(0xa9a599));
    }
}

/// O corpo: o plástico claro com a sombra no painel, a aba do pé, o friso
/// que separa as entradas e o símbolo no canto.
fn shell(p: &mut Pen) {
    const SEAM: f32 = 201.0;
    let (w, h) = (CONSOLE_W, CONSOLE_H);
    p.shadow((4.0, 6.0, w - 8.0, h - 6.0), 4.0, 12.0, 6.0, 26);
    p.rr((0.0, 0.0, w, h), 3.0, hex(0x8d897e));
    p.grad((0.0, 0.0, w, 40.0), 3.0, hex(0xdedbd5), hex(0xdedbd5));
    // Dois degradês, como no desenho: a quebra fica no friso.
    p.grad((0.0, 2.0, w, SEAM), 2.0, hex(0xc3bfb5), hex(0xb4b0a5));
    let foot = (0.0, SEAM - 4.0, w, h - 5.0 - SEAM + 4.0);
    p.grad(foot, 0.0, hex(0xb4b0a5), hex(0xaaa69b));
    p.rr((0.0, SEAM, w, 2.0), 0.0, hex(0x8a867b));
    p.rra((0.0, SEAM + 2.0, w, 1.0), 0.0, (255, 255, 255), 102);
    if let Some((iw, ih)) = p.image_size(PANEL_CONSOLE_LOGO_IMG) {
        let full_h = 79.0 * ih / iw.max(1.0);
        let part = (23.0 / 79.0, 0.0, 40.0 / 79.0, (50.0 / full_h).min(1.0));
        p.image_part(PANEL_CONSOLE_LOGO_IMG, part, (279.0, 12.0, 28.0, 35.0));
    }
}

/// Uma entrada rebaixada no plástico.
fn socket(p: &mut Pen, b: Box4) {
    p.rra((b.0, b.1 + 1.0, b.2, b.3), 4.0, (255, 255, 255), 90);
    p.rr(b, 4.0, hex(0x23211e));
    for (i, a) in [150u8, 105, 65, 32].into_iter().enumerate() {
        let i = i as f32;
        p.rra((b.0 + 1.5, b.1 + i, b.2 - 3.0, 1.0), 0.0, (0, 0, 0), a);
    }
}

/// O memory card encaixado (126×52, a ponta de cima na sombra da boca): a
/// etiqueta com o nome e o que o clique faz.
fn seated_card(p: &mut Pen, x: f32, y: f32, name: &str) {
    p.rra((x + 1.0, y + 5.0, 124.0, 50.0), 7.0, (0, 0, 0), 110);
    p.grad((x, y, 126.0, 52.0), 6.0, hex(0x7d796f), hex(0x6d695f));
    for i in 0..9 {
        let a = 150 - i * 16;
        // Acompanha o canto redondo do card.
        let d = (5.5 - i as f32).max(0.0);
        let e = 6.0 - (36.0 - d * d).sqrt();
        let b = (x + e, y + i as f32, 126.0 - 2.0 * e, 1.0);
        p.rra(b, 0.0, (0, 0, 0), a as u8);
    }
    p.rr((x + 7.0, y + 13.0, 112.0, 32.0), 2.0, hex(0xece6d6));
    let st = Ui::new(12.0, hex(0x25221c)).bold();
    let name = p.ellipsize(st, name, 104.0);
    p.center(x + 63.0, y + 22.0, st, &name);
    p.center(
        x + 63.0,
        y + 36.0,
        Ui::new(9.0, hex(0x5d574b)),
        tr!("Swap · Eject", "Trocar · Ejetar"),
    );
}

/// O que o console mostra agora.
pub(super) struct ConsoleLook<'a> {
    pub powered: bool,
    pub reset_pressed: bool,
    pub lid_open: bool,
    pub analog: bool,
    pub card: Option<&'a str>,
    pub card_motion: Option<(f32, bool)>,
    /// Há disco para desenhar; `disc_t`/`ejecting` dizem onde ele está.
    pub disc: bool,
    pub disc_t: f32,
    pub ejecting: bool,
    pub spin: f32,
}

/// Desenha o console com o canto do bloco na origem do lápis e devolve os
/// botões clicáveis.
pub(super) fn draw_console(p: &mut Pen, look: &ConsoleLook) -> Vec<(PanelButton, Rect)> {
    let (hx, hy) = HUB;
    shell(p);
    // O poço, com o friso duplo em volta.
    p.disc(hx, hy, 96.0, hex(0x8b877c));
    p.disc(hx, hy, 95.0, hex(0xa8a498));
    p.disc(hx, hy, 91.0, hex(0x77736a));
    p.disc(hx, hy, 90.0, hex(0x23211e));
    // Passa um pouco do friso, para não sobrar um fio escuro entre os dois.
    p.image(CD_READER_IMG, (hx - 90.7, hy - 90.7, 181.4, 181.4));

    // A mesa do eixo gira junto com o disco e aparece pelo furo dele.
    // Do tamanho da mesa pintada no leitor: maior, tapava a lente ao lado.
    p.image_spun(CD_SEAT_IMG, hx, hy, (40.5, 40.5), look.spin);
    let t = look.disc_t.clamp(0.0, 1.0);
    let place = if look.ejecting {
        (1.0 - t) * (1.0 - t)
    } else {
        t * t * (3.0 - 2.0 * t)
    };
    if look.disc && place > 0.0 {
        let from = -85.0;
        let cy = from + (hy - from) * place;
        p.image_spun(PANEL_CARTRIDGE_IMG, hx, cy, (170.0, 170.0), look.spin);
    }
    let seated = !look.disc || (place >= 1.0 && !look.ejecting);
    if seated && !look.lid_open {
        p.image(LID_GLASS_IMG, (hx - 90.0, hy - 90.0, 180.0, 180.0));
    }

    let mut hits = Vec::new();
    plastic(p, 32.0, 96.0, 20.0, look.reset_pressed);
    p.center(32.0, 96.0, Ui::new(9.0, hex(0x33302a)).bold(), "RESET");
    hits.push((PanelButton::Reset, p.hit((12.0, 76.0, 40.0, 40.0))));

    plastic(p, 36.0, 158.0, 27.0, look.powered);
    let dy = if look.powered { 1.0 } else { 0.0 };
    p.center(
        36.0,
        158.0 + dy,
        Ui::new(11.0, hex(0x1f6b38)).bold(),
        "POWER",
    );
    hits.push((PanelButton::Power, p.hit((9.0, 131.0, 54.0, 54.0))));
    let led = (32.0, 190.0, 8.0, 4.0);
    if look.powered {
        for (g, a) in [(4.0, 30u8), (2.5, 50), (1.2, 80)] {
            let b = (led.0 - g, led.1 - g, led.2 + 2.0 * g, led.3 + 2.0 * g);
            p.rra(b, 2.0 + g, LED_GREEN, a);
        }
        p.rr(led, 2.0, LED_GREEN);
    } else {
        p.rr(led, 2.0, hex(0x4b4740));
    }

    plastic(p, 284.0, 158.0, 27.0, false);
    let open = if look.lid_open { "CLOSE" } else { "OPEN" };
    p.center(284.0, 158.0, Ui::new(11.0, hex(0x234f94)).bold(), open);
    hits.push((PanelButton::Eject, p.hit((257.0, 131.0, 54.0, 54.0))));

    // Entrada do controle 1, com o botão ANALOG.
    let pad = (10.0, 211.0, 146.0, 50.0);
    socket(p, pad);
    p.mid(
        20.0,
        228.0,
        Ui::new(10.0, hex(0xe4dfd7)).bold(),
        tr!("PAD 1", "CONTROLE 1"),
    );
    p.mid(
        20.0,
        243.0,
        Ui::new(10.0, hex(0x6fe08a)).semi(),
        tr!("connected", "conectado"),
    );
    let key = (88.0, 223.0, 60.0, 26.0);
    p.grad(key, 4.0, hex(0xc8c4ba), hex(0xa39f94));
    p.mid(93.0, 236.0, Ui::new(8.5, hex(0x26241f)).bold(), "ANALOG");
    // Como no controle de verdade: vermelho = digital, verde = analógico.
    let lamp = if look.analog {
        hex(0x2fae49)
    } else {
        hex(0xe0342b)
    };
    p.disc(140.0, 236.0, 3.0, lamp);
    hits.push((PanelButton::Analog1, p.hit(key)));

    // Entrada do memory card.
    let slot = (164.0, 211.0, 146.0, 50.0);
    socket(p, slot);
    let (ct, _) = look.card_motion.unwrap_or((1.0, true));
    let ct = if look.card.is_some() {
        ct.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if ct < 1.0 {
        let cx = 164.0 + 73.0;
        p.center(
            cx,
            228.0,
            Ui::new(10.0, hex(0xe4dfd7)).bold(),
            "MEMORY CARD",
        );
        let st = Ui::new(12.0, BLUE_TEXT).semi();
        p.center(cx, 244.0, st, tr!("Insert a card", "Inserir card"));
    }
    if let Some(name) = look.card {
        // Entra subindo e ganhando corpo; em repouso fica 8 px para fora.
        let ease = 1.0 - (1.0 - ct) * (1.0 - ct);
        p.set_alpha(ease);
        if ease > 0.0 {
            seated_card(p, 174.0, 217.0 + (1.0 - ease) * 34.0, name);
        }
        p.set_alpha(1.0);
    }
    hits.push((PanelButton::Cards1, p.hit((164.0, 211.0, 146.0, 59.0))));
    hits
}
