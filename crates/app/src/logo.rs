//! Logos de jogo com letras pretas: no fundo escuro do painel elas somem.
//! Aqui a logo ganha um contorno claro em toda a volta, sem mudar as cores
//! dela. As que já se leem bem (letra clara ou colorida, mesmo com contorno
//! ou sombra preta) ficam iguais.
//!
//! É a regra do SixteeN: a escuridão é medida numa cópia pequena, sempre do
//! mesmo tamanho, e o contorno engrossa na proporção da imagem.
//!
//! A logo pronta vai para a tela por `set_soft_image`: a limpeza de arte
//! vazada do `set_image` tira o cinza translúcido em volta das capas 3D, e
//! numa logo de traço fino isso é a própria letra.

use image::{imageops, Rgba, RgbaImage};

/// O tamanho da cópia em que a escuridão é medida.
const MEASURED: (f32, f32) = (284.0, 80.0);
/// O espaço da logo no painel, em pontos: a base do contorno.
const SHOWN: (f32, f32) = (250.0, 116.0);
/// A espessura do contorno em pontos, com a borda suave.
const REACH: f32 = 2.6;
/// A cor do contorno (o claro do sistema).
const HALO: [u8; 3] = [0xE6, 0xE5, 0xEA];
/// Canal mais forte abaixo disto: some no fundo (cinza chumbo, 0x2F).
const DARK: u8 = 95;
/// Canal mais forte acima disto: dá para ler.
const BRIGHT: u8 = 125;
/// Raio da vizinhança em que se procura algo claro em volta do escuro.
const NEAR: i32 = 5;
/// Com menos disto de pixels claros em volta, o escuro é letra, e não
/// contorno ou sombra de uma letra clara.
const BRIGHT_SHARE: f32 = 0.3;
/// A parte da logo que precisa sumir no fundo para ela ganhar contorno.
const LOST_SHARE: f32 = 0.18;

/// A logo pronta para o painel, com o contorno se for escura.
pub fn prepare(w: u32, h: u32, rgba: Vec<u8>) -> (u32, u32, Vec<u8>) {
    let Some(img) = RgbaImage::from_raw(w, h, rgba) else {
        return (0, 0, Vec::new());
    };
    let img = outline_dark(&img).unwrap_or_else(|| bleed(img));
    (img.width(), img.height(), img.into_raw())
}

/// O transparente encostado na logo herda a cor dela (continua
/// transparente): o filtro linear da textura mistura letra com letra, sem
/// franja da cor que estava escondida ali.
fn bleed(mut img: RgbaImage) -> RgbaImage {
    let src = img.clone();
    let (w, h) = (src.width() as i32, src.height() as i32);
    for (x, y, p) in img.enumerate_pixels_mut().filter(|(_, _, p)| p[3] == 0) {
        let (x, y) = (x as i32, y as i32);
        let near = (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
            .filter(|&(nx, ny)| nx >= 0 && ny >= 0 && nx < w && ny < h)
            .map(|(nx, ny)| src.get_pixel(nx as u32, ny as u32))
            .max_by_key(|n| n[3])
            .filter(|n| n[3] > 0);
        if let Some(n) = near {
            *p = Rgba([n[0], n[1], n[2], 0]);
        }
    }
    img
}

/// Quantas vezes `img` é maior que a caixa em que ela cabe (nunca menos
/// de 1).
fn scale(img: &RgbaImage, fit: (f32, f32)) -> f32 {
    (img.width() as f32 / fit.0)
        .max(img.height() as f32 / fit.1)
        .max(1.0)
}

/// Quanto da logo (0 a 1) some num fundo escuro: pixels escuros sem quase
/// nada claro em volta.
fn lost_share(img: &RgbaImage) -> f32 {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let peak = |p: &Rgba<u8>| p[0].max(p[1]).max(p[2]);
    // (cheios, claros) acumulados, para contar uma vizinhança em O(1).
    let stride = (w + 1) as usize;
    let mut sum = vec![(0i32, 0i32); stride * (h + 1) as usize];
    for (x, y, p) in img.enumerate_pixels() {
        let i = (y as usize + 1) * stride + x as usize + 1;
        let solid = p[3] >= 128;
        let (a, b, c) = (sum[i - 1], sum[i - stride], sum[i - stride - 1]);
        sum[i] = (
            a.0 + b.0 - c.0 + solid as i32,
            a.1 + b.1 - c.1 + (solid && peak(p) > BRIGHT) as i32,
        );
    }
    let total = sum[sum.len() - 1].0;
    if total == 0 {
        return 0.0;
    }
    let lost = img
        .enumerate_pixels()
        .filter(|(_, _, p)| p[3] >= 128 && peak(p) < DARK)
        .filter(|&(x, y, _)| {
            let (x, y) = (x as i32, y as i32);
            let (x0, x1) = ((x - NEAR).max(0) as usize, (x + NEAR + 1).min(w) as usize);
            let (y0, y1) = ((y - NEAR).max(0) as usize, (y + NEAR + 1).min(h) as usize);
            let at = |x: usize, y: usize| sum[y * stride + x];
            let (a, b, c, d) = (at(x1, y1), at(x0, y1), at(x1, y0), at(x0, y0));
            let (solid, bright) = (a.0 - b.0 - c.0 + d.0, a.1 - b.1 - c.1 + d.1);
            (bright as f32) < solid as f32 * BRIGHT_SHARE
        })
        .count();
    lost as f32 / total as f32
}

/// A logo com o contorno claro (e a folga para ele caber), ou `None` se ela
/// já se lê bem no escuro.
pub fn outline_dark(img: &RgbaImage) -> Option<RgbaImage> {
    let m = scale(img, MEASURED);
    let lost = if m > 1.0 {
        let side = |v: u32| ((v as f32 / m).round() as u32).max(1);
        lost_share(&imageops::resize(
            img,
            side(img.width()),
            side(img.height()),
            imageops::FilterType::Lanczos3,
        ))
    } else {
        lost_share(img)
    };
    if lost < LOST_SHARE {
        return None;
    }
    // O contorno: cada pixel da beirada espalha a opacidade dele até
    // `reach`, com a borda suave. O miolo não precisa: fica por baixo da
    // própria logo.
    let reach = REACH * scale(img, SHOWN);
    let pad = reach.ceil() as u32;
    let (iw, ih) = img.dimensions();
    let (ow, oh) = (iw + 2 * pad, ih + 2 * pad);
    let r = pad as i32;
    let brush: Vec<(i32, i32, f32)> = (-r..=r)
        .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
        .map(|(dx, dy)| {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            (dx, dy, (reach - d).clamp(0.0, 1.0))
        })
        .filter(|(_, _, a)| *a > 0.0)
        .collect();
    let alpha = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= iw as i32 || y >= ih as i32 {
            0
        } else {
            img.get_pixel(x as u32, y as u32)[3]
        }
    };
    let mut halo = vec![0u8; (ow * oh) as usize];
    for (x, y, p) in img.enumerate_pixels().filter(|(_, _, p)| p[3] >= 40) {
        let (x, y) = (x as i32, y as i32);
        let inner = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .all(|(dx, dy)| alpha(x + dx, y + dy) == 255);
        if inner && p[3] == 255 {
            continue;
        }
        for &(dx, dy, a) in &brush {
            let o = ((y + r + dy) * ow as i32 + x + r + dx) as usize;
            halo[o] = halo[o].max((p[3] as f32 * a) as u8);
        }
    }
    // A logo por cima do contorno (alfa não multiplicado).
    Some(RgbaImage::from_fn(ow, oh, |x, y| {
        let under = halo[(y * ow + x) as usize] as f32 / 255.0;
        let inside = x >= pad && y >= pad && x < ow - pad && y < oh - pad;
        let top = if inside {
            *img.get_pixel(x - pad, y - pad)
        } else {
            Rgba([0; 4])
        };
        let ta = top[3] as f32 / 255.0;
        let a = ta + under * (1.0 - ta);
        // O transparente leva a cor do contorno: o filtro linear da textura
        // mistura claro com claro, sem franja escura na volta.
        if a <= 0.0 {
            return Rgba([HALO[0], HALO[1], HALO[2], 0]);
        }
        let mix = |c: usize| {
            ((top[c] as f32 * ta + HALO[c] as f32 * under * (1.0 - ta)) / a).round() as u8
        };
        Rgba([mix(0), mix(1), mix(2), (a * 255.0).round() as u8])
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: Rgba<u8> = Rgba([0; 4]);
    const BLACK: Rgba<u8> = Rgba([0, 0, 0, 255]);
    const YELLOW: Rgba<u8> = Rgba([250, 220, 0, 255]);

    /// Barras de 8 px ("letras") da cor dada, com contorno preto de 2 px,
    /// `k` vezes maiores.
    fn bars(fill: Rgba<u8>, k: u32) -> RgbaImage {
        RgbaImage::from_fn(240 * k, 40 * k, |x, y| match (x / k % 24, y / k) {
            (8..=15, 8..=31) => fill,
            (6..=17, 6..=33) => BLACK,
            _ => CLEAR,
        })
    }

    #[test]
    fn black_letters_get_a_light_outline_at_any_size() {
        for k in [1, 2, 4] {
            let src = bars(BLACK, k);
            let out = outline_dark(&src).expect("preta: ganha contorno");
            let pad = (out.width() - src.width()) / 2;
            assert!(pad >= 2 * k, "contorno fino demais em {k}x: {pad}");
            // Logo à esquerda da letra, claro; a letra continua preta; longe
            // dela, transparente.
            let light = out.get_pixel(6 * k - 1 + pad, 20 * k + pad).0;
            assert_eq!(light, [HALO[0], HALO[1], HALO[2], 255]);
            assert_eq!(*out.get_pixel(12 * k + pad, 20 * k + pad), BLACK);
            assert_eq!(out.get_pixel(0, 0)[3], 0);
        }
    }

    #[test]
    fn colored_letters_with_black_outline_stay_as_they_are() {
        for k in [1, 2, 4] {
            assert!(outline_dark(&bars(YELLOW, k)).is_none());
        }
        assert!(outline_dark(&RgbaImage::new(10, 10)).is_none());
    }

    /// Letra branca de traço fino, quase toda translúcida (Batman Forever):
    /// chega à textura com a opacidade que tinha.
    #[test]
    fn thin_translucent_letters_are_kept() {
        let src = RgbaImage::from_fn(60, 20, |x, _| match x % 10 {
            4 | 6 => Rgba([200, 200, 200, 120]),
            5 => Rgba([255, 255, 255, 230]),
            _ => CLEAR,
        });
        assert!(outline_dark(&src).is_none());
        let out = bleed(src.clone());
        assert!(src.pixels().zip(out.pixels()).all(|(a, b)| a[3] == b[3]));
        assert_eq!(*out.get_pixel(4, 9), *src.get_pixel(4, 9));
        assert_eq!(out.get_pixel(3, 9).0, [200, 200, 200, 0]);
    }
}
