//! Mobília da TV: fechar/minimizar/maximizar, o "AV 1" e o anel de foco.

use super::kit::*;
use super::ui_font::Ui;
use super::*;

/// Onde os três botões da janela foram desenhados no último quadro.
#[derive(Clone, Copy)]
pub(super) struct WindowButtons {
    pub close: Rect,
    pub minimize: Rect,
    pub maximize: Rect,
}

impl WindowButtons {
    /// Antes do primeiro quadro: fora da tela, nenhum clique cai neles.
    pub fn none() -> Self {
        let r = Rect::new(-100, -100, 1, 1);
        WindowButtons {
            close: r,
            minimize: r,
            maximize: r,
        }
    }
}

/// Diâmetro dos botões da janela e a folga até o canto do gabinete: os três
/// cabem no canto escuro da moldura, fora do vidro curvo.
const CHROME_D: f32 = 24.0;
const CHROME_MARGIN: f32 = 11.0;
const CHROME_GAP: f32 = 8.0;

/// Um botão redondo da moldura (o `slot`-ésimo a partir da esquerda), com o
/// acabamento dos controles do queixo da TV e o ícone em traço. Devolve a
/// área de clique, um pouco maior que o desenho.
fn draw_chrome_button(canvas: &mut WindowCanvas, slot: u8, icon: &[Vec<(f32, f32)>]) -> Rect {
    use super::ui_shapes::{round_rect, round_rect_vgradient, stroke};
    let d = CHROME_D;
    let x = CHROME_MARGIN + slot as f32 * (d + CHROME_GAP);
    let y = CHROME_MARGIN;
    round_rect(canvas, x, y + 2.0, d, d, d / 2.0, (6, 6, 6, 255));
    round_rect(canvas, x, y, d, d, d / 2.0, (88, 83, 78, 255));
    round_rect_vgradient(
        canvas,
        x + 1.0,
        y + 1.0,
        d - 2.0,
        d - 2.0,
        d / 2.0 - 1.0,
        (61, 57, 54),
        (36, 33, 31),
    );
    let (cx, cy) = (x + d / 2.0, y + d / 2.0);
    let lines: Vec<Vec<(f32, f32)>> = icon
        .iter()
        .map(|l| l.iter().map(|&(px, py)| (cx + px, cy + py)).collect())
        .collect();
    stroke(canvas, &lines, 1.8, (228, 223, 215));
    let pad = CHROME_GAP / 2.0;
    Rect::new(
        (x - pad) as i32,
        (y - pad) as i32,
        (d + pad * 2.0) as u32,
        (d + pad * 2.0) as u32,
    )
}

/// Fechar, minimizar e maximizar, no canto superior esquerdo do gabinete: por
/// cima de tudo, em todas as telas, em janela e em tela cheia. O terceiro
/// mostra o que faz agora: um quadro (ir para a tela cheia) ou dois
/// sobrepostos (voltar à janela).
pub(super) fn draw_window_buttons(canvas: &mut WindowCanvas, fullscreen: bool) -> WindowButtons {
    let k = 3.8;
    let square =
        |l: f32, t: f32, d: f32| vec![(l, t), (l + d, t), (l + d, t + d), (l, t + d), (l, t)];
    let maximize = if fullscreen {
        vec![
            square(-4.5, -1.5, 6.0),
            vec![(-1.5, -4.5), (4.5, -4.5), (4.5, 1.5)],
        ]
    } else {
        vec![square(-4.0, -4.0, 8.0)]
    };
    WindowButtons {
        close: draw_chrome_button(canvas, 0, &[vec![(-k, -k), (k, k)], vec![(k, -k), (-k, k)]]),
        minimize: draw_chrome_button(canvas, 1, &[vec![(-4.5, 0.0), (4.5, 0.0)]]),
        maximize: draw_chrome_button(canvas, 2, &maximize),
    }
}

/// O verde vivo do que a TV escreve na própria tela.
pub(super) const OSD_GREEN: Rgb = (70, 224, 106);
/// O cinza claro das linhas secundárias dos avisos do queixo.
pub(super) const LIGHT_GREY_ROW: Rgb = (235, 235, 225);

/// Uma linha na letra de visor da TV, com o brilho do fósforo em volta.
/// Devolve a largura.
pub(super) fn osd_text(p: &mut Pen, x: f32, top: f32, px: f32, c: Rgb, s: &str) -> f32 {
    let st = Ui::new(px, c).lcd();
    let d = px / 18.0;
    for (dx, dy) in [
        (-1.0, 0.0),
        (1.0, 0.0),
        (0.0, -1.0),
        (0.0, 1.0),
        (-0.7, -0.7),
        (0.7, 0.7),
        (-0.7, 0.7),
        (0.7, -0.7),
    ] {
        p.text(x + dx * d, top + dy * d, st.alpha(28), s);
    }
    p.text(x, top, st, s)
}

/// O "AV 1" do canto do vidro: a TV fica na entrada composta. `p` está nas
/// medidas do vidro (846 de largura).
pub(super) fn draw_av_osd(p: &mut Pen) {
    osd_text(p, 676.0, 44.0, 54.0, OSD_GREEN, "AV 1");
}

/// O anel do foco do controle em volta de um botão: contorno azul claro
/// acompanhando o canto, com um filete escuro por fora para ler sobre
/// qualquer plástico.
pub(super) fn draw_focus_ring(canvas: &mut WindowCanvas, r: Rect) {
    let (w, h) = (r.width() as f32, r.height() as f32);
    // Botão redondo ganha anel redondo.
    let round = (w - h).abs() < 3.0;
    let path = |grow: f32| {
        let (x, y) = (r.x() as f32 - grow, r.y() as f32 - grow);
        let (w, h) = (w + 2.0 * grow, h + 2.0 * grow);
        let q = if round { w.min(h) / 2.0 } else { 10.0 + grow };
        let mut pts = ui_shapes::arc(x + q, y + q, q, 180.0, 270.0);
        pts.extend(ui_shapes::arc(x + w - q, y + q, q, 270.0, 360.0));
        pts.extend(ui_shapes::arc(x + w - q, y + h - q, q, 0.0, 90.0));
        pts.extend(ui_shapes::arc(x + q, y + h - q, q, 90.0, 180.0));
        pts.push((x, y + q));
        vec![pts]
    };
    ui_shapes::stroke(canvas, &path(3.0), 6.0, (10, 10, 14));
    ui_shapes::stroke(canvas, &path(3.0), 3.0, FOCUS);
}
