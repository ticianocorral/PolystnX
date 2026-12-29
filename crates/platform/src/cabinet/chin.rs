//! O queixo da TV: a marca, os avisos curtos e a caixa de controles com a
//! entrada AV 1 (os três plugues ligados), o volume, o menu e o liga.

use super::kit::*;
use super::ui_font::Ui;
use super::*;
use crate::tr;

/// Quanto tempo o aviso de abertura degradado segura o chin (a consequência
/// merece ser lida com calma).
pub(super) const SW_NOTICE_TTL: Duration = Duration::from_secs(10);

/// O aviso residente do chin na abertura — linhas já pareadas com cor e o
/// prazo. Hoje só a degradação (renderer por software); a versão e o nome
/// do renderer saíram do queixo.
pub(super) struct ChinNotice {
    pub(super) lines: Vec<(String, (u8, u8, u8))>,
    pub(super) until: Instant,
}

/// As linhas do aviso degradado — pura para o teste fixar o contrato: o
/// título no âmbar de aviso, a consequência no
/// cinza claro do chin. Degradado, não morto.
pub(super) fn sw_notice_rows() -> [(&'static str, (u8, u8, u8)); 2] {
    [
        (
            tr!("NO GPU ACCELERATION", "SEM ACELERAÇÃO DE GPU"),
            (240, 180, 60),
        ),
        (
            tr!("REDUCED PERFORMANCE", "DESEMPENHO REDUZIDO"),
            LIGHT_GREY_ROW,
        ),
    ]
}

/// O aviso de abertura quando o renderer caiu em software (nenhum driver de
/// hardware da lista do hint subiu).
pub(super) fn sw_boot_notice() -> ChinNotice {
    ChinNotice {
        lines: sw_notice_rows()
            .iter()
            .map(|(l, c)| (l.to_string(), *c))
            .collect(),
        until: Instant::now() + SW_NOTICE_TTL,
    }
}

/// A linha do painel de desempenho — pura para o teste fixar o formato:
/// ASCII de atlas (sem °/·), dois espaços entre segmentos e os segmentos
/// cuja leitura falhou simplesmente omitidos.
pub(super) fn perf_line(fps: u32, cpu: Option<u32>, ram_mb: Option<u32>) -> String {
    let mut parts = vec![format!("{fps} FPS")];
    if let Some(c) = cpu {
        parts.push(format!("CPU {c}C"));
    }
    if let Some(m) = ram_mb {
        parts.push(format!("RAM {m} MB"));
    }
    parts.join("  ")
}

/// O painel de desempenho do modo dev, na faixa da moldura acima do vidro,
/// centrado nele.
pub(super) fn draw_perf_overlay(p: &mut Pen, band_h: f32, line: &str) {
    let st = Ui::new(13.0, LIGHT_GREY_ROW);
    let w = p.measure(st, line) + 24.0;
    let b = (423.0 - w / 2.0, -band_h / 2.0 - 12.0, w, 24.0);
    p.rra(b, 12.0, (0, 0, 0), 150);
    p.center(423.0, -band_h / 2.0, st, line);
}

/// Altura da caixa de controles e a largura de cada item dela.
const BOX_H: f32 = 46.0;
const ITEMS: [f32; 4] = [98.0, 60.0, 42.0, 40.0];
const ITEM_GAP: f32 = 18.0;
/// A distância entre as tomadas do AV 1.
const JACK_STEP: f32 = 24.0;

/// O colorido dos plugues: vídeo, áudio esquerdo e direito.
const PLUGS: [Rgb; 3] = [hex(0xf0b414), hex(0xe4e2ea), hex(0xcc1a1e)];

/// Quanto o fim do alívio, a ponta mais perto de quem olha, cai abaixo do
/// centro da tomada.
const PLUG_DROP: f32 = 9.6;

/// O cabo preto de um plugue: sai do alívio em (`x0`, `y0`) na direção de
/// quem olha e cai pelo peso até `end`, no pé da TV.
fn av_cable(p: &mut Pen, (x0, y0): (f32, f32), end: (f32, f32)) {
    let (x1, y1) = end;
    let curve = |dx: f32| -> Vec<(f32, f32)> {
        (0..=16)
            .map(|i| {
                let t = i as f32 / 16.0;
                (x0 + (x1 - x0) * t * t + dx, y0 + (y1 - y0) * t)
            })
            .collect()
    };
    p.stroke(&[curve(0.0)], 5.6, hex(0x000000));
    p.stroke(&[curve(0.0)], 4.4, hex(0x1d1b1b));
    p.stroke(&[curve(-0.6)], 1.7, hex(0x3d3a39));
    p.stroke(&[curve(-0.8)], 0.7, hex(0x676361));
}

/// Um plugue RCA espetado de frente na tomada em (`cx`, `cy`), visto um
/// pouco de cima: fatias redondas da parede da TV até a ponta do alívio,
/// cada uma um tanto mais baixa que a de trás.
fn av_plug(p: &mut Pen, cx: f32, cy: f32, c: Rgb) {
    let shade = |c: Rgb, k: f32| {
        let f = |v: u8| (v as f32 * k).clamp(0.0, 255.0) as u8;
        (f(c.0), f(c.1), f(c.2))
    };
    // Uma fatia: a borda escura e o miolo claro puxado para a luz.
    let slice = |p: &mut Pen, y: f32, r: f32, c: Rgb, k: f32| {
        p.disc(cx, y, r, shade(c, k * 0.74));
        p.disc(cx - r * 0.07, y - r * 0.05, r * 0.88, shade(c, k));
    };
    // A tomada na TV: o rebaixo, a flange cromada e o furo.
    p.disc(cx, cy + 0.8, 10.8, hex(0x3b3733));
    p.disc(cx, cy, 10.6, hex(0x050505));
    p.disc(cx, cy, 9.6, hex(0x5d5a56));
    p.disc(cx - 0.3, cy - 0.4, 9.0, hex(0xa9a6a1));
    p.disc(cx, cy, 8.2, hex(0x0b0a0a));
    // A sombra do plugue na flange.
    p.rra((cx - 6.4, cy - 4.0, 15.0, 16.0), 7.5, (0, 0, 0), 120);
    // O colar de metal, quase todo dentro da tomada.
    for i in 0..3 {
        let t = i as f32 / 2.0;
        slice(p, cy - 0.6 + t, 6.8, hex(0xc4c3c1), 0.7 + 0.3 * t);
    }
    // O corpo colorido.
    let body = |t: f32| cy + 0.9 + 4.0 * t;
    p.disc(cx, body(0.0), 7.6, shade(c, 0.4));
    for i in 0..=8 {
        let t = i as f32 / 8.0;
        slice(p, body(t), 7.4, c, 0.84 + 0.14 * t);
    }
    // O ombro, que fecha no alívio.
    for i in 0..=8 {
        let t = i as f32 / 8.0;
        let r = 7.2 - 3.0 * t * t;
        slice(p, cy + 5.0 + 1.6 * t, r, c, 1.0 + 0.14 * t);
    }
    // O alívio em anéis, do mesmo plástico, com o sulco escuro entre eles.
    for i in 0..3 {
        let t = i as f32;
        let (y, r) = (cy + 7.2 + t * 1.2, 4.1 - t * 0.3);
        p.disc(cx, y, r, shade(c, 0.32));
        slice(p, y + 0.6, r - 0.15, c, 1.04 + 0.05 * t);
    }
    // O furo por onde o cabo sai.
    p.disc(cx, cy + PLUG_DROP + 0.4, 2.9, hex(0x080707));
}

/// O queixo inteiro. `p` tem a origem no canto inferior esquerdo do vidro e
/// as medidas dele (846 de largura); `h` é a altura até o pé da janela.
/// `side` é a moldura à esquerda do vidro, até a borda da janela.
/// `lines` é o aviso da vez, entre a marca e os controles.
pub(super) fn draw_chin(
    p: &mut Pen,
    side: f32,
    h: f32,
    on: bool,
    lines: &[(String, Rgb)],
) -> TvChinControls {
    if h < 40.0 {
        return TvChinControls::offscreen(); // queixo curto demais: sem controles
    }
    let mid = h * 0.5;

    // A marca, como no SixteeN: na borda esquerda do vidro, centrada na
    // fileira dos controles, a pelo menos 35 da borda da janela (a moldura
    // daqui é mais fina que a de lá). O símbolo recortado do logo e o nome.
    let mut left = (35.0 - side).max(0.0);
    if let Some((iw, ih)) = p.image_size(PANEL_CONSOLE_LOGO_IMG) {
        let full_h = 79.0 * ih / iw.max(1.0);
        let part = (23.0 / 79.0, 0.0, 40.0 / 79.0, (50.0 / full_h).min(1.0));
        let b = (left, mid - 13.75, 22.0, 27.5);
        p.image_part(PANEL_CONSOLE_LOGO_IMG, part, b);
        left += 27.0;
    }
    if p.image(BRAND_LOGO_ID, (left, mid - 12.25, 81.0, 23.6))
        .is_some()
    {
        left += 81.0;
    }

    let bw = 32.0 + ITEMS.iter().sum::<f32>() + ITEM_GAP * 3.0;
    let (bx, by) = (846.0 - bw, mid - BOX_H / 2.0);
    p.rr((bx, by + 1.0, bw, BOX_H), 10.0, hex(0x3a3632));
    p.rr((bx, by, bw, BOX_H), 10.0, hex(0x100f0e));
    p.rra((bx + 1.0, by, bw - 2.0, 5.0), 3.0, (0, 0, 0), 120);

    let cap = Ui::new(8.0, CAPTION).semi().track(0.14);
    let cap_mid = by + BOX_H - 9.0;
    let key_mid = by + 17.5;
    let ink = if on { hex(0xe2ddd5) } else { hex(0x9b958c) };
    let mut x = bx + 16.0;

    // AV 1: a legenda ao lado, para os cabos descerem livres.
    p.mid(x, key_mid, cap, "AV 1");
    let jack = |i: usize| x + 40.0 + i as f32 * JACK_STEP;
    let jack_y = by + 16.0;
    // O cabo sai da ponta do plugue, na frente dele.
    for (i, c) in PLUGS.into_iter().enumerate() {
        av_plug(p, jack(i), jack_y, c);
        let end = (jack(1) + (i as f32 - 1.0) * (JACK_STEP - 2.2), h + 2.0);
        av_cable(p, (jack(i), jack_y + PLUG_DROP + 0.6), end);
    }
    x += ITEMS[0] + ITEM_GAP;

    // VOLUME: as duas metades de uma tecla só.
    let vol = (x, key_mid - 11.5, 60.0, 23.0);
    p.key(vol, 7.0);
    p.rr((x + 29.5, vol.1 + 1.0, 1.0, 21.0), 0.0, hex(0x141211));
    let st = Ui::new(14.0, ink).semi();
    p.center(x + 15.0, key_mid, st, "−");
    p.center(x + 45.0, key_mid, st, "+");
    p.center(x + 30.0, cap_mid, cap, "VOLUME");
    let vol_down = p.hit((x, by, 30.0, BOX_H));
    let vol_up = p.hit((x + 30.0, by, 30.0, BOX_H));
    x += ITEMS[1] + ITEM_GAP;

    let menu = (x, key_mid - 10.5, 42.0, 21.0);
    p.key(menu, 10.5);
    let st = Ui::new(9.0, ink).semi().track(0.06);
    p.center(x + 21.0, key_mid, st, "MENU");
    p.center(x + 21.0, cap_mid, cap, tr!("PICTURE", "IMAGEM"));
    let menu_hit = p.hit((x, by, 42.0, BOX_H));
    x += ITEMS[2] + ITEM_GAP;

    let power = (x, key_mid - 12.5, 25.0, 25.0);
    p.key(power, 12.5);
    let ring = ui_shapes::arc(x + 12.5, key_mid, 4.2, 0.0, 180.0)
        .into_iter()
        .chain(ui_shapes::arc(x + 12.5, key_mid, 4.2, 180.0, 360.0))
        .collect();
    p.stroke(&[ring], 1.7, if on { hex(0xd3cdc4) } else { ink });
    let led = (x + 36.0, key_mid);
    if on {
        p.led(led.0, led.1, 3.0, LED_GREEN);
    } else {
        p.disc(led.0, led.1, 3.0, hex(0x3a3631));
    }
    p.center(x + 19.0, cap_mid, cap, "POWER");

    // O aviso da vez, no vão entre a marca e a caixa.
    if !lines.is_empty() {
        let (x0, x1) = (left + 16.0, bx - 16.0);
        let top = mid - lines.len() as f32 * 9.5;
        for (i, (line, c)) in lines.iter().enumerate() {
            let st = Ui::new(13.0, *c);
            let st = if i == 0 { st.semi() } else { st };
            let line = p.ellipsize(st, line, x1 - x0);
            p.center((x0 + x1) / 2.0, top + 9.5 + i as f32 * 19.0, st, &line);
        }
    }

    TvChinControls {
        vol_down,
        vol_up,
        power: p.hit(power),
        menu: menu_hit,
    }
}
