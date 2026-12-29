//! O painel lateral: jogo, tela inicial, configurações e estante. Chapado,
//! ao lado da TV. Medidas do desenho (360×800), ampliadas em telas altas.

use super::console::{draw_console, ConsoleLook, CONSOLE_H, CONSOLE_W};
use super::kit::*;
use super::ui_font::Ui;
use super::*;
use crate::tr;

/// Where the side panel sits: a column on the right, `PANEL_FRAC` of the
/// window, clamped so it neither collapses nor swallows a small window.
/// Acima de 800 px de altura (tela cheia) ela cresce, e o console com ela,
/// mas só com a sobra lateral da TV: a imagem 4:3 do jogo não encolhe.
pub(super) fn panel_rect(out_w: u32, out_h: u32) -> Rect {
    let base = ((out_w as f32) * PANEL_FRAC).clamp(PANEL_MIN as f32, PANEL_MAX as f32);
    let h = out_h as f32;
    // 360 em 800 px de altura, 500 em 1080: a sobra vai para o painel, não
    // para as laterais das caixas de som
    let grown = (PANEL_MAX as f32 + (h - 800.0) * 140.0 / 280.0).min(PANEL_GROWN_MAX as f32);
    let tube_h = h * (1.0 - BEZEL_TOP - BEZEL_CHIN);
    let tv_w = tube_h * 4.0 / 3.0 / (1.0 - 2.0 * BEZEL_SIDE);
    let w = grown.min(out_w as f32 - tv_w).max(base).round() as u32;
    let w = w.min(out_w.saturating_sub(64));
    Rect::new((out_w - w) as i32, 0, w, out_h)
}

/// A escala do conteúdo do painel: 1 em 800 px de altura, 1,2 em 1080, sem
/// nunca ficar mais estreito que o desenho.
fn panel_scale(rect: Rect) -> f32 {
    let by_h = 1.0 + (rect.height() as f32 / 800.0 - 1.0) * 0.571;
    by_h.min(rect.width() as f32 / PANEL_MAX as f32).max(0.4)
}

/// O fundo do painel e o lápis já na escala; devolve também a largura e a
/// altura do painel nas medidas do desenho.
fn open_panel<'a>(
    canvas: &'a mut WindowCanvas,
    font: &'a mut Fonts,
    images: &'a HashMap<u64, ImgTex>,
    rect: Rect,
) -> (Pen<'a>, f32, f32) {
    canvas.set_blend_mode(BlendMode::Blend);
    let (x, y, w, h) = (rect.x(), rect.y(), rect.width(), rect.height());
    ui_shapes::vgradient(canvas, x, y, w, h, hex(0x1a1816), hex(0x121110));
    for (dx, c) in [(0, hex(0x2e2b27)), (1, hex(0x0a0909))] {
        canvas.set_draw_color(Color::RGB(c.0, c.1, c.2));
        let _ = canvas.fill_rect(Rect::new(x + dx, y, 1, h));
    }
    let k = panel_scale(rect);
    let p = Pen::new(canvas, font, images, (x as f32, y as f32), k);
    (p, w as f32 / k, h as f32 / k)
}

const PAD: f32 = 20.0;
const GAP: f32 = 14.0;
/// A altura do visor da sessão, no pé do painel.
const SESSION_H: f32 = 44.0;

/// O cartão de comandos do painel largo: a altura de uma linha, a da legenda
/// com a folga, o que sobra no mínimo para as notas fixadas, e a largura útil
/// do painel (em pixels) a partir da qual ele entra.
const COMMAND_ROW: f32 = 38.0;
const CAPTION_H: f32 = 22.0;
const PINS_MIN: f32 = 200.0;
const WIDE_MIN_PX: u32 = 420;

/// O nome por extenso de um comando, que só cabe no cartão largo.
fn long_label(short: &str) -> &str {
    match short {
        "Notas" => "Anotações",
        "Shot" => "Screenshot",
        other => other,
    }
}

/// O ícone em traço de um comando, num quadro de 24×24 centrado em (cx, cy).
fn command_icon(p: &mut Pen, kind: PanelButton, cx: f32, cy: f32, size: f32, c: Rgb) {
    let k = size / 24.0;
    let at = |(x, y): (f32, f32)| (cx + (x - 12.0) * k, cy + (y - 12.0) * k);
    let line = |pts: &[(f32, f32)]| pts.iter().map(|&q| at(q)).collect::<Vec<_>>();
    let arc = |ax: f32, ay: f32, r: f32, a0: f32, a1: f32| {
        ui_shapes::arc(ax, ay, r, a0, a1)
            .into_iter()
            .map(at)
            .collect::<Vec<_>>()
    };
    let book = || {
        let mut body = arc(6.0, 5.0, 2.0, 180.0, 270.0);
        body.extend(line(&[(19.0, 3.0), (19.0, 19.0), (6.0, 19.0)]));
        body.extend(arc(6.0, 21.0, 2.0, 270.0, 180.0));
        body.push(at((4.0, 5.0)));
        vec![body, line(&[(9.0, 7.0), (15.0, 7.0)])]
    };
    let lines: Vec<Vec<(f32, f32)>> = match kind {
        PanelButton::Notebook | PanelButton::ConsoleManual => book(),
        PanelButton::PrintScreen => vec![
            line(&[
                (4.0, 8.0),
                (7.0, 8.0),
                (9.0, 5.0),
                (15.0, 5.0),
                (17.0, 8.0),
                (20.0, 8.0),
                (20.0, 19.0),
                (4.0, 19.0),
                (4.0, 8.0),
            ]),
            arc(12.0, 13.0, 3.5, 0.0, 360.0),
        ],
        PanelButton::SaveState => vec![
            line(&[(12.0, 4.0), (12.0, 15.0)]),
            line(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]),
            line(&[(5.0, 19.0), (19.0, 19.0)]),
        ],
        PanelButton::LoadState => vec![
            line(&[(12.0, 15.0), (12.0, 4.0)]),
            line(&[(7.0, 9.0), (12.0, 4.0), (17.0, 9.0)]),
            line(&[(5.0, 19.0), (19.0, 19.0)]),
        ],
        PanelButton::Settings => vec![
            arc(12.0, 12.0, 3.0, 0.0, 360.0),
            line(&[(12.0, 3.0), (12.0, 6.0)]),
            line(&[(12.0, 18.0), (12.0, 21.0)]),
            line(&[(3.0, 12.0), (6.0, 12.0)]),
            line(&[(18.0, 12.0), (21.0, 12.0)]),
            line(&[(5.6, 5.6), (7.7, 7.7)]),
            line(&[(16.3, 16.3), (18.4, 18.4)]),
            line(&[(5.6, 18.4), (7.7, 16.3)]),
            line(&[(16.3, 7.7), (18.4, 5.6)]),
        ],
        _ => vec![arc(12.0, 12.0, 6.0, 0.0, 360.0)],
    };
    p.stroke(&lines, 1.8 * k, c);
}

/// O que o painel precisa saber além do jogo carregado.
pub(super) struct PanelView<'a> {
    pub spin: f32,
    pub session: Duration,
    pub core_prompt: Option<&'a str>,
    pub dev_mode: bool,
    pub core_status: Option<&'a str>,
    pub nameplate: &'a str,
    /// Há versão nova do app / do núcleo (a seta verde ao lado da versão).
    pub updates: (bool, bool),
}

/// As setas verdes de update desenhadas (app, núcleo).
pub(super) type UpdateArrowRects = (Option<Rect>, Option<Rect>);

/// Desenha o painel do jogo, ou o da tela inicial sem jogo carregado.
/// Devolve os botões clicáveis e as setas de update.
pub(super) fn draw_panel(
    canvas: &mut WindowCanvas,
    font: &mut Fonts,
    images: &HashMap<u64, ImgTex>,
    panel: Option<&PanelInfo>,
    rect: Rect,
    view: &PanelView,
) -> (Vec<(PanelButton, Rect)>, UpdateArrowRects) {
    if rect.width() == 0 {
        return (Vec::new(), (None, None));
    }
    let (mut p, w, h) = open_panel(canvas, font, images, rect);
    match panel {
        Some(panel) => (draw_game(&mut p, panel, w, h, view), (None, None)),
        None => draw_home(&mut p, w, h, view),
    }
}

/// Um logo dentro da altura dada; sem arte, o título. Devolve o y seguinte.
fn logo_or_title(p: &mut Pen, id: Option<u64>, title: &str, b: Box4) -> f32 {
    if let Some(drawn) = id.and_then(|id| p.image(id, b)) {
        // Uma arte larga e baixa não deixa um vão embaixo.
        return b.1 + drawn.3 + (b.3 - drawn.3) / 2.0;
    }
    let st = Ui::new(22.0, INK).bold();
    let mut y = b.1;
    for line in p.wrap(st, title, b.2).iter().take(3) {
        p.text(b.0, y, st, line);
        y += 27.0;
    }
    y
}

/// A altura do seletor de fixados e a largura dele inteiro.
const STEP_H: f32 = 24.0;
const STEP_W: f32 = STEP_H * 2.0 + 44.0;

/// O seletor "‹ 2 / 5 ›" no pé do papel, encostado à direita em `right`:
/// duas teclas redondas cor de tinta em volta do contador. Devolve os dois
/// cliques, um pouco maiores que as teclas.
fn pin_stepper(
    p: &mut Pen,
    right: f32,
    y: f32,
    (pos, count): (usize, usize),
    paper: Rgb,
) -> [Rect; 2] {
    const INK: Rgb = hex(0x2e281e);
    let x = right - STEP_W;
    let mid = y + STEP_H / 2.0;
    p.rra((x, y, STEP_W, STEP_H), STEP_H / 2.0, INK, 30);
    let st = Ui::new(12.0, hex(0x4a4232)).semi();
    p.center(x + STEP_W / 2.0, mid, st, &format!("{pos} / {count}"));
    [(x, -1.0f32), (right - STEP_H, 1.0)].map(|(bx, dir)| {
        let cx = bx + STEP_H / 2.0;
        p.disc(cx, mid, STEP_H / 2.0, INK);
        let (tip, back) = (cx + 2.2 * dir, cx - 2.2 * dir);
        let arrow = vec![(back, mid - 4.5), (tip, mid), (back, mid + 4.5)];
        p.stroke(&[arrow], 2.0, paper);
        p.hit((bx - 4.0, y - 4.0, STEP_H + 8.0, STEP_H + 8.0))
    })
}

/// O bloco "Notas fixadas": o print e a anotação fixados, lado a lado, com
/// setas quando há mais de um de cada.
fn draw_pins(p: &mut Pen, panel: &PanelInfo, b: Box4, buttons: &mut Vec<(PanelButton, Rect)>) {
    let (x, y0, w, room) = b;
    if room < 90.0 {
        return;
    }
    let y = p.caption(x, y0, tr!("Pinned notes", "Notas fixadas")) + 8.0;
    let room = room - (y - y0);
    let text = panel.text_note.as_deref().filter(|t| !t.trim().is_empty());
    let thumb = panel
        .has_note_thumb
        .then(|| p.image_size(PANEL_NOTE_IMG))
        .flatten();
    if text.is_none() && thumb.is_none() {
        p.border((x, y, w, 66.0), 10.0, 1.0, TILE_EDGE, hex(0x161412));
        let cx = x + w / 2.0;
        let st = Ui::new(13.0, hex(0xb8b1a6));
        p.center(
            cx,
            y + 23.0,
            st,
            tr!(
                "No screenshot or note is pinned",
                "Não há print nem anotação fixados"
            ),
        );
        let st = Ui::new(12.0, CAPTION);
        p.center(
            cx,
            y + 43.0,
            st,
            tr!("Pin them in the notebook", "Fixe pelo caderno de anotações"),
        );
        return;
    }

    // Os dois ficam lado a lado; um só usa a largura toda.
    let both = text.is_some() && thumb.is_some();
    let photo_w = if both { (w - 10.0) * 0.58 } else { w };
    let mut height = 0.0f32;
    if let Some((iw, ih)) = thumb {
        const SHEET: Rgb = hex(0xe4e0d6);
        let st = Ui::new(12.0, hex(0x2e281e));
        let name = panel.note_caption.trim();
        let many = panel.note_thumb_pos.1 > 1;
        // Num papel largo, o nome e o seletor dividem a linha.
        let one_row = !both && many && !name.is_empty();
        let name_h = if name.is_empty() || one_row {
            0.0
        } else {
            5.0 + st.line_h()
        };
        let foot = name_h + if many { 6.0 + STEP_H } else { 0.0 };
        // O print inteiro, sem corte, no maior tamanho que couber.
        let s = ((photo_w - 16.0) / iw).min((room - 14.0 - foot) / ih);
        let (dw, dh) = (iw * s, ih * s);
        let card_w = if both {
            photo_w
        } else {
            (dw + 16.0).max(240.0).min(w)
        };
        let px = if both { x } else { x + (w - card_w) / 2.0 };
        height = 14.0 + dh + foot;
        p.shadow((px, y, card_w, height), 0.0, 9.0, 5.0, 16);
        p.rr((px, y, card_w, height), 0.0, SHEET);
        p.image(PANEL_NOTE_IMG, (px + 8.0, y + 8.0, card_w - 16.0, dh));
        let below = y + 8.0 + dh;
        if name_h > 0.0 {
            let name = p.ellipsize(st, name, card_w - 16.0);
            p.mid(px + 8.0, below + 5.0 + st.line_h() / 2.0, st, &name);
        }
        if many {
            let top = below + name_h + 6.0;
            if one_row {
                let name = p.ellipsize(st, name, card_w - 26.0 - STEP_W);
                p.mid(px + 8.0, top + STEP_H / 2.0, st, &name);
            }
            let right = px + card_w - 8.0;
            let [a, b] = pin_stepper(p, right, top, panel.note_thumb_pos, SHEET);
            buttons.push((PanelButton::PanelPhotoPrev, a));
            buttons.push((PanelButton::PanelPhotoNext, b));
        }
    }
    if let Some(text) = text {
        const SHEET: Rgb = hex(0xf0e296);
        const LINE: f32 = 17.6;
        let (nx, nw) = if both {
            (x + photo_w + 10.0, w - photo_w - 10.0)
        } else {
            (x, w)
        };
        let st = Ui::new(13.0, hex(0x2e281e));
        let side = if both { 10.0 } else { 14.0 };
        let many = panel.text_note_pos.1 > 1;
        let foot = if many { STEP_H + 12.0 } else { 8.0 };
        let lines = p.wrap(st, text, nw - 2.0 * side);
        let fit = (((room - 16.0 - foot) / LINE).floor().max(1.0)) as usize;
        let mut shown: Vec<String> = lines.iter().take(fit).cloned().collect();
        if lines.len() > fit {
            if let Some(last) = shown.last_mut() {
                *last = p.ellipsize(st, &format!("{last}…"), nw - 2.0 * side);
            }
        }
        // Ao lado do print, o papel acompanha a altura dele.
        let nh = (16.0 + LINE * shown.len() as f32 + foot).max(height);
        p.shadow((nx, y, nw, nh), 0.0, 9.0, 5.0, 16);
        p.rr((nx, y, nw, nh), 0.0, SHEET);
        p.rr((nx, y, nw, 8.0), 0.0, hex(0xdeca76));
        for (i, line) in shown.iter().enumerate() {
            p.mid(nx + side, y + 16.0 + LINE * (i as f32 + 0.5), st, line);
        }
        if many {
            let at = (nx + nw - 8.0, y + nh - 6.0 - STEP_H);
            let [a, b] = pin_stepper(p, at.0, at.1, panel.text_note_pos, SHEET);
            buttons.push((PanelButton::PanelTextPrev, a));
            buttons.push((PanelButton::PanelTextNext, b));
        }
    }
}

/// A coluna do jogo: logo, comandos, notas fixadas, console e sessão.
fn draw_game(
    p: &mut Pen,
    panel: &PanelInfo,
    w: f32,
    h: f32,
    view: &PanelView,
) -> Vec<(PanelButton, Rect)> {
    let (x, iw) = (PAD, w - 2.0 * PAD);
    let mut buttons = Vec::new();
    let logo = panel.has_logo.then_some(PANEL_LOGO_IMG);
    let mut y = logo_or_title(p, logo, &panel.title, (x, PAD, iw, 72.0)) + GAP;

    let commands: Vec<&(PanelButton, String, bool)> = panel
        .commands
        .iter()
        .filter(|(k, _, _)| {
            !matches!(
                k,
                PanelButton::Power | PanelButton::Eject | PanelButton::Reset
            )
        })
        .collect();
    // No painel largo (Full HD) os comandos vão num cartão de duas colunas;
    // nas janelas menores, numa fila de blocos. O cartão só entra se deixar
    // o lugar das notas fixadas.
    let lines = commands.len().div_ceil(2);
    let card_h = COMMAND_ROW * lines as f32;
    let pins_top = y + CAPTION_H + card_h + GAP;
    let console_top = h - PAD - SESSION_H - GAP - CONSOLE_H * iw / CONSOLE_W;
    let wide = p.hit((x, y, iw, 1.0)).width() >= WIDE_MIN_PX;
    if !commands.is_empty() && wide && pins_top + PINS_MIN <= console_top - GAP {
        p.caption(x, y, tr!("Commands", "Comandos"));
        y += CAPTION_H;
        p.border((x, y, iw, card_h), 10.0, 1.0, TILE_EDGE, TILE);
        let cw = iw / 2.0;
        for (i, (kind, label, enabled)) in commands.into_iter().enumerate() {
            let (line, col) = (i / 2, i % 2);
            let b = (
                x + col as f32 * cw,
                y + COMMAND_ROW * line as f32,
                cw,
                COMMAND_ROW,
            );
            let (icon, ink) = if panel.powered && *enabled {
                (hex(0xbdb7ae), TEXT)
            } else {
                (hex(0x5f5a53), OFF)
            };
            let mid = b.1 + b.3 / 2.0;
            command_icon(p, *kind, b.0 + 21.0, mid, 16.0, icon);
            let st = Ui::new(12.5, ink);
            let label = p.ellipsize(st, long_label(label), cw - 39.0 - 12.0);
            p.mid(b.0 + 39.0, mid, st, &label);
            if col == 0 && line > 0 {
                p.rule(x + 1.0, b.1, iw - 2.0, TILE_EDGE);
            }
            buttons.push((*kind, p.hit(b)));
        }
        p.rr((x + cw - 0.5, y + 1.0, 1.0, card_h - 2.0), 0.0, TILE_EDGE);
        y += card_h + GAP;
    } else if !commands.is_empty() {
        let n = commands.len() as f32;
        let cw = (iw - 6.0 * (n - 1.0)) / n;
        for (i, (kind, label, enabled)) in commands.into_iter().enumerate() {
            let b = (x + i as f32 * (cw + 6.0), y, cw, 50.0);
            let lit = panel.powered && *enabled;
            p.border(b, 10.0, 1.0, TILE_EDGE, TILE);
            let (icon, ink) = if lit {
                (hex(0xbdb7ae), hex(0xd3cdc4))
            } else {
                (hex(0x5f5a53), OFF)
            };
            let cx = b.0 + cw / 2.0;
            command_icon(p, *kind, cx, y + 18.0, 18.0, icon);
            let st = Ui::new(10.0, ink);
            let label = p.ellipsize(st, label, cw - 6.0);
            p.center(cx, y + 38.0, st, &label);
            buttons.push((*kind, p.hit(b)));
        }
        y += 50.0 + GAP;
    }

    let cs = iw / CONSOLE_W;
    let foot = h - PAD - SESSION_H;
    let console_y = foot - GAP - CONSOLE_H * cs;
    draw_pins(p, panel, (x, y, iw, console_y - GAP - y), &mut buttons);

    let (t, ejecting) = panel.cartridge_motion.unwrap_or((1.0, false));
    buttons.extend(draw_console(
        &mut p.sub(x, console_y, cs),
        &ConsoleLook {
            powered: panel.powered,
            reset_pressed: panel.reset_pressed,
            lid_open: panel.lid_open,
            analog: panel.analog1,
            card: panel.card1_label.as_deref(),
            card_motion: panel.card_motion,
            disc: panel.disc_in,
            disc_t: t,
            ejecting,
            spin: view.spin,
        },
    ));

    // O visor da sessão, com o brilho do fósforo.
    let secs = view.session.as_secs();
    let stamp = if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    };
    // Na largura de "0:00:00", para não mudar quando passa de uma hora.
    let cap = Ui::new(9.0, hex(0x8a857e)).semi().track(0.16);
    let digits = Ui::new(22.0, BLUE_TEXT).lcd();
    let sw = p.measure(digits, "0:00:00").max(p.measure(digits, &stamp)) + 24.0;
    p.rr((x, foot + 1.0, sw, SESSION_H), 8.0, hex(0x2e2b27));
    p.rr((x, foot, sw, SESSION_H), 8.0, hex(0x0c0b0a));
    for (k, a) in [(0.0, 200), (1.0, 120), (2.0, 60), (3.0, 25)] {
        p.rra((x + 6.0, foot + k, sw - 12.0, 1.0), 0.0, (0, 0, 0), a);
    }
    let dx = x + 12.0;
    p.mid(dx, foot + 12.0, cap, tr!("SESSION", "SESSÃO"));
    let mid = foot + 29.0;
    for (ox, oy) in [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)] {
        p.mid(dx + ox, mid + oy, digits.alpha(60), &stamp);
    }
    p.mid(dx, mid, digits, &stamp);

    // Quantos cheats estão valendo; a luz fica apagada quando nenhum.
    let on = panel.cheats.iter().filter(|(_, on)| *on).count();
    let (text, st) = match on {
        0 => (
            tr!("No cheats on", "Nenhum cheat ligado").to_string(),
            Ui::new(12.0, LABEL),
        ),
        1 => (
            tr!("1 cheat on", "1 cheat ligado").to_string(),
            Ui::new(13.0, TEXT).semi(),
        ),
        n => (
            tr!(format!("{n} cheats on"), format!("{n} cheats ligados")),
            Ui::new(13.0, TEXT).semi(),
        ),
    };
    let mid = foot + SESSION_H / 2.0;
    let led = x + iw - p.right(x + iw, mid, st, &text) - 10.0;
    if on > 0 {
        p.led(led, mid, 4.0, LED_GREEN);
    } else {
        p.disc(led, mid, 4.0, hex(0x3e3a35));
    }
    buttons
}

/// A seta verde de "há versão nova".
fn update_arrow(p: &mut Pen, x: f32, mid: f32) -> Rect {
    let c = LED_GREEN;
    p.stroke(
        &[
            vec![(x + 6.0, mid + 5.0), (x + 6.0, mid - 5.0)],
            vec![
                (x + 2.0, mid - 1.0),
                (x + 6.0, mid - 5.0),
                (x + 10.0, mid - 1.0),
            ],
        ],
        2.0,
        c,
    );
    p.hit((x - 4.0, mid - 12.0, 20.0, 24.0))
}

/// A coluna da tela inicial: marca, estante, manual e configurações, o
/// console vazio e as versões no pé.
fn draw_home(
    p: &mut Pen,
    w: f32,
    h: f32,
    view: &PanelView,
) -> (Vec<(PanelButton, Rect)>, UpdateArrowRects) {
    let (x, iw) = (PAD, w - 2.0 * PAD);
    let mut buttons = Vec::new();
    let mut y = PAD + 6.0;
    match p.image_size(PANEL_CONSOLE_LOGO_IMG) {
        Some((lw, lh)) => {
            let hh = 118.0 * lh / lw.max(1.0);
            p.image(PANEL_CONSOLE_LOGO_IMG, (x, y, iw, hh));
            y += hh + 10.0 + GAP;
        }
        None => {
            p.center(x + iw / 2.0, y + 20.0, Ui::new(26.0, INK).bold(), BRAND);
            y += 40.0 + GAP;
        }
    }
    buttons.push((PanelButton::Insert, p.accent((x, y, iw, 52.0), "", "")));
    let st = Ui::new(15.0, hex(0xf3f7ff)).semi().track(0.08);
    let label = tr!("GAME SHELF", "ESTANTE DE GAMES");
    let left = x + (iw - p.measure(st, label) - 10.0 - p.keycap_w("A")) / 2.0;
    let right = left + p.mid(left, y + 26.0, st, label);
    p.keycap(right + 10.0, y + 26.0, "A");
    y += 52.0 + GAP;

    const ROW: f32 = 46.0;
    let mut rows = vec![
        (
            PanelButton::ConsoleManual,
            tr!("Console manual", "Manual do console"),
            "",
        ),
        (
            PanelButton::Settings,
            tr!("Settings", "Configurações"),
            "START",
        ),
    ];
    if view.dev_mode {
        rows.push((PanelButton::Dev, "Dev", ""));
    }
    let list_h = ROW * rows.len() as f32 + 2.0;
    p.border((x, y, iw, list_h), 10.0, 1.0, TILE_EDGE, TILE);
    for (i, (kind, label, key)) in rows.into_iter().enumerate() {
        let ry = y + 1.0 + i as f32 * ROW;
        let mid = ry + ROW / 2.0;
        if i > 0 {
            p.rule(x + 1.0, ry, iw - 2.0, TILE_EDGE);
        }
        command_icon(p, kind, x + 24.0, mid, 18.0, hex(0xbdb7ae));
        let mut lx = x + 45.0;
        if !key.is_empty() {
            lx += p.keycap(lx, mid, key) + 10.0;
        }
        p.mid(lx, mid, Ui::new(14.0, TEXT), label);
        buttons.push((kind, p.hit((x, ry, iw, ROW))));
    }
    y += list_h + GAP;

    // O pé: as duas versões, cada uma com a seta quando há update.
    let st = Ui::new(11.0, CAPTION);
    let mid = h - PAD - st.line_h() / 2.0;
    let mut names = view.nameplate.lines();
    // Só a versão: o nome já está na logo.
    let app = names.next().unwrap_or("").trim();
    let app = app.strip_prefix(BRAND).unwrap_or(app).trim();
    let core = names.next().unwrap_or("").trim();
    let mut arrows = (None, None);
    let aw = p.mid(x, mid, st, app);
    if view.updates.0 {
        arrows.0 = Some(update_arrow(p, x + aw + 6.0, mid));
    }
    let right = if view.updates.1 {
        arrows.1 = Some(update_arrow(p, x + iw - 12.0, mid));
        x + iw - 18.0
    } else {
        x + iw
    };
    p.right(right, mid, st, core);

    let cs = iw / CONSOLE_W;
    let console_y = h - PAD - st.line_h() - GAP - CONSOLE_H * cs;
    // Aqui o console é só mobília: sem jogo, nenhum botão dele age.
    draw_console(
        &mut p.sub(x, console_y, cs),
        &ConsoleLook {
            powered: false,
            reset_pressed: false,
            lid_open: false,
            analog: false,
            card: None,
            card_motion: None,
            disc: false,
            disc_t: 0.0,
            ejecting: false,
            spin: view.spin,
        },
    );

    let warn = Ui::new(12.0, PANEL_WARN);
    if let Some(label) = view.core_prompt {
        let text = tr!(
            "To play, download the PCSX Rearmed core first.",
            "Para jogar é necessário baixar o núcleo PCSX Rearmed."
        );
        for line in p.wrap(warn, text, iw) {
            p.text(x, y, warn, &line);
            y += 17.0;
        }
        let b = (x, y + 5.0, iw, 40.0);
        if b.1 + b.3 <= console_y {
            let r = p.soft(b, label, "", true);
            buttons.push((PanelButton::CoreDownload, r));
        }
    } else if let Some(status) = view.core_status {
        for line in p.wrap(warn, status, iw).iter().take(3) {
            p.text(x, y, warn, line);
            y += 17.0;
        }
    }
    (buttons, arrows)
}

/// O painel das configurações: título, a lista de seções e o Voltar.
pub(super) fn draw_settings_panel(
    canvas: &mut WindowCanvas,
    font: &mut Fonts,
    images: &HashMap<u64, ImgTex>,
    panel: Option<&SettingsPanelInfo>,
    rect: Rect,
) -> Vec<(SettingsButton, Rect)> {
    if rect.width() == 0 {
        return Vec::new();
    }
    let (mut p, w, h) = open_panel(canvas, font, images, rect);
    let p = &mut p;
    let (x, iw) = (PAD, w - 2.0 * PAD);
    let Some(panel) = panel else {
        return Vec::new();
    };
    let title = Ui::new(26.0, INK).bold();
    let shown = p.ellipsize(title, &panel.title, iw);
    p.text(x, PAD + 30.0, title, &shown);
    let y = PAD + 30.0 + title.line_h() + 16.0;

    let back = (x, h - PAD - 40.0, iw, 40.0);
    let mut buttons = vec![(
        SettingsButton::Back,
        p.soft(back, tr!("Back", "Voltar"), "", true),
    )];

    let n = panel.sections.len();
    let row = 44.0f32.min((back.1 - GAP - y - 2.0) / n.max(1) as f32);
    p.border((x, y, iw, row * n as f32 + 2.0), 10.0, 1.0, TILE_EDGE, TILE);
    for (i, name) in panel.sections.iter().enumerate() {
        let ry = y + 1.0 + i as f32 * row;
        let lit = i == panel.selected;
        if lit {
            // As pontas da lista acompanham o canto do cartão.
            let b = (x + 1.0, ry, iw - 2.0, row);
            let edge = i == 0 || i + 1 == n;
            p.rr(b, if edge { 9.0 } else { 0.0 }, hex(0x3a3631));
            if edge && n > 1 {
                let cy = if i == 0 { ry + 10.0 } else { ry };
                p.rr((b.0, cy, b.2, row - 10.0), 0.0, hex(0x3a3631));
            }
        }
        if i > 0 {
            p.rule(x + 1.0, ry, iw - 2.0, TILE_EDGE);
        }
        let st = if lit {
            Ui::new(14.0, INK).semi()
        } else {
            Ui::new(14.0, hex(0xc9c3b9))
        };
        let mut nx = x + 15.0;
        if lit {
            // A seta aponta para a TV, onde a seção está aberta.
            nx += p.mid(nx, ry + row / 2.0, Ui::new(14.0, LABEL), "‹") + 8.0;
        }
        p.mid(nx, ry + row / 2.0, st, name);
        buttons.push((SettingsButton::Section(i), p.hit((x, ry, iw, row))));
    }
    buttons
}

/// Uma linha rótulo/valor da ficha do jogo.
fn kv_row(p: &mut Pen, x: f32, y: f32, w: f32, label: &str, value: &str) {
    let mid = y + 16.0;
    let lw = p.mid(x + 2.0, mid, Ui::new(13.5, LABEL), label);
    let st = Ui::new(13.5, INK);
    let value = p.ellipsize(st, value, w - lw - 18.0);
    p.right(x + w - 2.0, mid, st, &value);
    p.rule(x, y + 32.0, w, hex(0x2a2723));
}

/// O painel da estante: a arte do jogo em foco, as abas, a ficha (ou a
/// imagem da aba) e os botões. Sem jogo em foco, só os botões.
pub(super) fn draw_shelf_panel(
    canvas: &mut WindowCanvas,
    font: &mut Fonts,
    images: &HashMap<u64, ImgTex>,
    panel: Option<&ShelfPanelInfo>,
    rect: Rect,
) -> Vec<(ShelfButton, Rect)> {
    if rect.width() == 0 {
        return Vec::new();
    }
    let (mut p, w, h) = open_panel(canvas, font, images, rect);
    let buttons = draw_shelf_column(&mut p, panel, w, h);
    let focus = panel.and_then(|p| p.focus);
    if let Some((_, r)) = buttons.iter().find(|(b, _)| Some(*b) == focus) {
        canvas.set_draw_color(Color::RGB(BLUE_TEXT.0, BLUE_TEXT.1, BLUE_TEXT.2));
        for e in 2..4 {
            let (w, h) = (r.width() + 2 * e, r.height() + 2 * e);
            let _ = canvas.draw_rect(Rect::new(r.x() - e as i32, r.y() - e as i32, w, h));
        }
    }
    buttons
}

fn draw_shelf_column(
    p: &mut Pen,
    panel: Option<&ShelfPanelInfo>,
    w: f32,
    h: f32,
) -> Vec<(ShelfButton, Rect)> {
    const GAP: f32 = 12.0;
    let (x, iw) = (PAD, w - 2.0 * PAD);
    let mut buttons = Vec::new();

    let mut bottom = h - PAD - 36.0;
    let half = (iw - 8.0) / 2.0;
    let r = p.soft(
        (x, bottom, half, 36.0),
        tr!("Settings", "Configurações"),
        "",
        true,
    );
    buttons.push((ShelfButton::Settings, r));
    let r = p.soft(
        (x + half + 8.0, bottom, half, 36.0),
        tr!("Back", "Voltar"),
        "",
        true,
    );
    buttons.push((ShelfButton::Back, r));
    if let Some(fav) = panel.and_then(|p| p.favorite) {
        bottom -= 8.0 + 42.0;
        let label = if fav {
            tr!("★ Remove favorite", "★ Remover favorito")
        } else {
            tr!("★ Add favorite", "★ Favoritar")
        };
        let r = p.soft((x, bottom, iw, 42.0), label, "", true);
        buttons.push((ShelfButton::ToggleFavorite, r));
    }
    if let Some(working) = panel.and_then(|p| p.create_poly) {
        bottom -= 8.0 + 36.0;
        let label = if working {
            tr!("Creating .poly…", "Criando .poly…")
        } else {
            tr!("Create .poly", "Criar .poly")
        };
        let r = p.soft((x, bottom, iw, 36.0), label, "", !working);
        if !working {
            buttons.push((ShelfButton::CreatePoly, r));
        }
    }
    let Some(panel) = panel else {
        return buttons;
    };
    if panel.title.is_empty() {
        // Sem jogo em foco (o histórico, a estante vazia): só a marca.
        p.image(
            PANEL_CONSOLE_LOGO_IMG,
            (x + iw / 2.0 - 59.0, PAD + 6.0, 118.0, 110.0),
        );
        return buttons;
    }
    let limit = bottom - GAP;

    let logo_w = 250.0f32.min(iw);
    let logo = (x + (iw - logo_w) / 2.0, PAD, logo_w, 116.0);
    let mut y = match panel.logo_img.and_then(|id| p.image_size(id)) {
        Some((lw, lh)) => {
            let lh = (logo_w * lh / lw.max(1.0)).min(116.0);
            logo_or_title(p, panel.logo_img, "", (logo.0, PAD, logo_w, lh))
        }
        None => logo_or_title(p, None, &panel.title, (x, PAD, iw, 116.0)),
    } + GAP;
    if panel.play {
        let r = p.accent((x, y, iw, 42.0), tr!("Play", "Jogar"), "A");
        buttons.push((ShelfButton::Play, r));
        y += 42.0 + 2.0 + GAP;
        // O histórico: só o jogo da linha e o botão, sem a ficha.
        if panel.favorite.is_none() {
            return buttons;
        }
    }

    let has = |s: PanelSection| match s {
        PanelSection::CapaTraseira => panel.backcover_img.is_some(),
        PanelSection::Cartucho => panel.cartridge_img.is_some(),
        PanelSection::Informacoes => {
            panel.release.is_some()
                || !panel.info.is_empty()
                || panel.hltb.is_some()
                || panel.igdb.is_some()
        }
        PanelSection::Manual => panel.manual_first_page.is_some(),
    };
    p.rr((x, y, iw, 72.0), 10.0, hex(0x0c0b0a));
    let tab_w = (iw - 6.0) / 2.0;
    for (n, (sec, label)) in [
        (PanelSection::Informacoes, tr!("information", "informações")),
        (
            PanelSection::CapaTraseira,
            tr!("back cover", "capa traseira"),
        ),
        (PanelSection::Manual, "manual"),
        (PanelSection::Cartucho, tr!("disc", "disco")),
    ]
    .into_iter()
    .enumerate()
    {
        let b = (
            x + 3.0 + (n % 2) as f32 * tab_w,
            y + 3.0 + (n / 2) as f32 * 33.0,
            tab_w,
            33.0,
        );
        let st = if panel.section == sec {
            p.rr(b, 7.0, hex(0x3a3631));
            Ui::new(13.5, INK).semi()
        } else if has(sec) {
            Ui::new(13.5, hex(0xc4bdb2))
        } else {
            Ui::new(13.5, OFF)
        };
        p.center(b.0 + tab_w / 2.0, b.1 + 16.5, st, label);
        buttons.push((ShelfButton::PanelJump(sec), p.hit(b)));
    }
    y += 72.0 + GAP;

    let (image, hit, empty) = match panel.section {
        PanelSection::CapaTraseira => (
            panel.backcover_img,
            ShelfButton::Backcover,
            tr!("no back cover", "sem capa traseira"),
        ),
        PanelSection::Cartucho => (
            panel.cartridge_img,
            ShelfButton::Cartridge,
            tr!("no disc", "sem disco"),
        ),
        PanelSection::Manual => (
            panel.manual_first_page,
            ShelfButton::Manual,
            tr!("no manual", "sem manual"),
        ),
        PanelSection::Informacoes => {
            draw_facts(p, panel, x, y, iw, limit);
            return buttons;
        }
    };
    match image.and_then(|id| p.image(id, (x, y, iw, (limit - y).max(1.0)))) {
        Some(b) => buttons.push((hit, p.hit(b))),
        None => {
            p.text(x, y, Ui::new(13.5, LABEL), empty);
        }
    }
    buttons
}

/// A aba de informações, como no SixteeN: a ficha e, embaixo, os blocos do
/// IGDB e do HowLongToBeat lado a lado. Com mais linhas do que cabe, `scroll`
/// pula as primeiras; os blocos ficam garantidos.
fn draw_facts(p: &mut Pen, panel: &ShelfPanelInfo, x: f32, y: f32, w: f32, limit: f32) {
    const ROW_H: f32 = 33.0;
    let release = panel
        .release
        .iter()
        .map(|r| (tr!("released", "lançamento"), r.as_str()));
    let info = panel.info.iter().map(|(l, v)| (l.as_str(), v.as_str()));
    let rows: Vec<(&str, &str)> = release.chain(info).collect();
    let has_tiles = panel.igdb.is_some() || panel.hltb.is_some();
    if rows.is_empty() && !has_tiles {
        p.text(
            x,
            y,
            Ui::new(13.5, LABEL),
            tr!("no information", "sem informações"),
        );
        return;
    }
    let mut y = y;
    if !rows.is_empty() {
        p.caption(x, y, tr!("General information", "Informações gerais"));
        y += 18.0;
        let room = limit - y - if has_tiles { GAP + STAT_H } else { 0.0 };
        let fit = (room / ROW_H).floor().max(0.0) as usize;
        let start = panel.scroll.min(rows.len().saturating_sub(fit));
        for (l, v) in rows.iter().skip(start).take(fit) {
            kv_row(p, x, y, w, l, v);
            y += ROW_H;
        }
        y += GAP;
    }
    if !has_tiles || y + STAT_H > limit + 1.0 {
        return;
    }
    let half = (w - 10.0) / 2.0;
    let igdb = panel.igdb.as_ref().map(|i| {
        let (value, unit) = i.nota.split_once(" / ").unwrap_or((&i.nota, ""));
        (i.icon, value, unit)
    });
    let hltb = panel.hltb.as_ref().map(|h| {
        let value = h.rows.first().map_or("", |r| r.text.as_str());
        (h.icon, value, "")
    });
    stat_tile(p, x, y, half, "IGDB", igdb);
    stat_tile(p, x + half + 10.0, y, half, "HowLongToBeat", hltb);
}

/// Altura de um bloco de número.
const STAT_H: f32 = 70.0;

/// Um bloco de número: o ícone e o nome pequenos e, embaixo, o número grande
/// ("92" + " / 100"). `data` é `(ícone, valor, de quanto)`; sem dado, um
/// travessão apagado.
fn stat_tile(p: &mut Pen, x: f32, y: f32, w: f32, name: &str, data: Option<(u64, &str, &str)>) {
    p.border((x, y, w, STAT_H), 10.0, 1.0, TILE_EDGE, TILE);
    let left = x + 13.0;
    let mut name_x = left;
    if let Some((icon, ..)) = data {
        p.image(icon, (left, y + 11.0, 20.0, 20.0));
        name_x += 26.0;
    }
    let st = Ui::new(11.0, LABEL);
    let name = p.ellipsize(st, name, x + w - 4.0 - name_x);
    p.mid(name_x, y + 21.0, st, &name);
    let mid = y + 48.0;
    let mut big = Ui::new(22.0, INK).bold();
    match data {
        Some((_, value, unit)) if !value.is_empty() => {
            let small = Ui::new(12.0, CAPTION);
            let unit = match unit {
                "" => String::new(),
                u => format!(" / {u}"),
            };
            while p.measure(big, value) + p.measure(small, &unit) > w - 24.0 && big.px > 12.0 {
                big.px -= 1.0;
            }
            let vw = p.mid(left, mid, big, value);
            // Os dois na mesma linha de base: o menor desce a diferença.
            p.mid(left + vw, mid + (big.px - small.px) * 0.36, small, &unit);
        }
        _ => {
            p.mid(left, mid, Ui::new(22.0, hex(0x6f6a63)).bold(), "—");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_keeps_the_width_of_the_approved_design() {
        assert_eq!(panel_rect(1280, 800).width(), 360);
        assert_eq!(panel_rect(1920, 1080).width(), 500);
        assert!((panel_scale(panel_rect(1920, 1080)) - 1.2).abs() < 0.01);
        assert_eq!(panel_scale(panel_rect(1280, 800)), 1.0);
    }
}
