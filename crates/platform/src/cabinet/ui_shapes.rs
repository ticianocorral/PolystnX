//! Formas do acabamento novo: retângulos arredondados com borda suave
//! (cobertura parcial no pixel da borda), círculos, degradês verticais e o
//! botão "chip" das telas — o que o CSS do protótipo desenha com
//! `border-radius` e `linear-gradient`.

use sdl3::pixels::{Color, FColor};
use sdl3::render::{FPoint, FRect, Texture, Vertex, WindowCanvas};

/// Um retângulo arredondado em pixels físicos.
#[derive(Clone, Copy)]
struct Shape {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
}

impl Shape {
    /// Lados retos caem em pixels inteiros, para a linha sair nítida. Os
    /// círculos ficam onde estão: arredondar tiraria os anéis do centro.
    fn new(x: f32, y: f32, w: f32, h: f32, r: f32) -> Self {
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        if (w - h).abs() < 0.01 && r >= w / 2.0 - 0.01 {
            return Self { x, y, w, h, r };
        }
        let (x0, y0) = (x.round(), y.round());
        let (w, h) = ((x + w).round() - x0, (y + h).round() - y0);
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        Self {
            x: x0,
            y: y0,
            w,
            h,
            r,
        }
    }

    fn rows(&self) -> std::ops::Range<i32> {
        self.y.floor() as i32..(self.y + self.h).ceil() as i32
    }

    /// Quanto do pixel a forma cobre, pela distância do centro dele à borda.
    fn cover(&self, px: i32, py: i32) -> f32 {
        let q = |p: i32, o: f32, len: f32| {
            (p as f32 + 0.5 - o - len / 2.0).abs() - (len / 2.0 - self.r)
        };
        let (qx, qy) = (q(px, self.x, self.w), q(py, self.y, self.h));
        let out = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0);
        (0.5 + self.r - out).clamp(0.0, 1.0)
    }

    /// Os pixels [l, r) da linha cobertos por inteiro (vazio = nenhum).
    fn solid(&self, py: i32) -> (i32, i32) {
        let cy = py as f32 + 0.5 - self.y;
        let dy = (self.r - cy).max(cy - (self.h - self.r)).max(0.0);
        let r = (self.r - 0.5).max(0.0);
        let mid = (self.x + self.w / 2.0).floor() as i32;
        if dy > r + 0.001 {
            return (mid, mid);
        }
        let inset = if dy > 0.0 {
            self.r - (r * r - dy * dy).max(0.0).sqrt()
        } else {
            0.5
        };
        let l = (self.x + inset - 0.501).ceil() as i32;
        let e = (self.x + self.w - inset + 0.501).floor() as i32;
        if e > l {
            (l, e)
        } else {
            (mid, mid)
        }
    }
}

/// Pinta uma linha da forma: o miolo de uma vez e a borda pixel a pixel.
fn shape_row(canvas: &mut WindowCanvas, s: &Shape, py: i32, c: (u8, u8, u8, u8), k: f32) {
    let mut put = |x: i32, w: i32, cov: f32| {
        let a = (c.3 as f32 * cov).round() as u8;
        if w > 0 && a > 0 {
            canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, a));
            let r = FRect::new(x as f32 / k, py as f32 / k, w as f32 / k, 1.0 / k);
            let _ = canvas.fill_rect(r);
        }
    };
    let (l, e) = s.solid(py);
    put(l, e - l, 1.0);
    let (first, last) = (s.x.floor() as i32, (s.x + s.w).ceil() as i32);
    for x in (first..l).rev() {
        let cov = s.cover(x, py);
        if cov <= 0.0 && x < l - 1 {
            break;
        }
        put(x, 1, cov);
    }
    for x in e..last {
        let cov = s.cover(x, py);
        if cov <= 0.0 && x > e {
            break;
        }
        put(x, 1, cov);
    }
}

/// Uma linha de pixel de `l` a `rr`, com cobertura parcial nas pontas.
/// `l`, `rr` e `py` em pixels físicos (o canvas em escala `k`).
pub(crate) fn row(
    canvas: &mut WindowCanvas,
    py: i32,
    l: f32,
    rr: f32,
    c: (u8, u8, u8, u8),
    k: f32,
) {
    canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
    let px = |x: f32, w: f32| FRect::new(x / k, py as f32 / k, w / k, 1.0 / k);
    let li = l.ceil();
    let ri = rr.floor();
    if ri > li {
        canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, c.3));
        let _ = canvas.fill_rect(px(li, ri - li));
    }
    let lf = li - l;
    if lf > 0.01 {
        canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, (c.3 as f32 * lf) as u8));
        let _ = canvas.fill_rect(px(li - 1.0, 1.0));
    }
    let rf = rr - ri;
    if rf > 0.01 && ri >= li {
        canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, (c.3 as f32 * rf) as u8));
        let _ = canvas.fill_rect(px(ri, 1.0));
    }
}

/// A escala do canvas (2 em tela Retina): as formas são calculadas linha
/// a linha em pixels físicos.
fn dpi(canvas: &WindowCanvas) -> f32 {
    canvas.scale().0.max(1.0)
}

/// Retângulo cheio de cantos arredondados (raio `r`), com a borda suave em
/// toda a volta.
pub fn round_rect(
    canvas: &mut WindowCanvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    c: (u8, u8, u8, u8),
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let k = dpi(canvas);
    let s = Shape::new(x * k, y * k, w * k, h * k, r * k);
    canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
    for py in s.rows() {
        shape_row(canvas, &s, py, c, k);
    }
}

/// Retângulo arredondado com borda de `bw` px: a borda por fora, o fundo
/// por dentro.
#[allow(clippy::too_many_arguments)]
pub fn round_rect_border(
    canvas: &mut WindowCanvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    bw: f32,
    border: (u8, u8, u8, u8),
    fill: (u8, u8, u8, u8),
) {
    // A borda tem a mesma espessura dos quatro lados, em pixels inteiros.
    let k = dpi(canvas);
    let snap = |v: f32| (v * k).round() / k;
    let (x0, y0) = (snap(x), snap(y));
    let (w, h) = (snap(x + w) - x0, snap(y + h) - y0);
    let (x, y, bw) = (x0, y0, snap(bw).max(1.0 / k));
    round_rect(canvas, x, y, w, h, r, border);
    round_rect(
        canvas,
        x + bw,
        y + bw,
        w - 2.0 * bw,
        h - 2.0 * bw,
        (r - bw).max(0.0),
        fill,
    );
}

/// Degradê vertical num retângulo reto.
pub fn vgradient(
    canvas: &mut WindowCanvas,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    top: (u8, u8, u8),
    bottom: (u8, u8, u8),
) {
    let col = |c: (u8, u8, u8)| FColor {
        r: c.0 as f32 / 255.0,
        g: c.1 as f32 / 255.0,
        b: c.2 as f32 / 255.0,
        a: 1.0,
    };
    let (x0, y0, x1, y1) = (
        x as f32,
        y as f32,
        (x + w as i32) as f32,
        (y + h as i32) as f32,
    );
    let v = |px: f32, py: f32, c: FColor| Vertex {
        position: FPoint::new(px, py),
        color: c,
        tex_coord: FPoint::new(0.0, 0.0),
    };
    let verts = [
        v(x0, y0, col(top)),
        v(x1, y0, col(top)),
        v(x1, y1, col(bottom)),
        v(x0, y1, col(bottom)),
    ];
    let _ = canvas.render_geometry(&verts, None::<&Texture>, &[0i32, 1, 2, 0, 2, 3][..]);
}

/// Retângulo arredondado com degradê vertical: cada linha na cor
/// interpolada.
#[allow(clippy::too_many_arguments)]
pub fn round_rect_vgradient(
    canvas: &mut WindowCanvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    top: (u8, u8, u8),
    bottom: (u8, u8, u8),
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let k = dpi(canvas);
    let s = Shape::new(x * k, y * k, w * k, h * k, r * k);
    let (y0, y1) = (s.rows().start, s.rows().end);
    canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
    let n = (y1 - y0 - 1).max(1) as f32;
    let lerp = |a: u8, b: u8, t: f32| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    for py in y0..y1 {
        let t = (py - y0) as f32 / n;
        let c = (
            lerp(top.0, bottom.0, t),
            lerp(top.1, bottom.1, t),
            lerp(top.2, bottom.2, t),
            255,
        );
        shape_row(canvas, &s, py, c, k);
    }
}

/// Traça poli-linhas com espessura `w` e pontas redondas, anti-serrilhado
/// pela distância de cada pixel ao traço (os ícones SVG do protótipo).
pub fn stroke(canvas: &mut WindowCanvas, lines: &[Vec<(f32, f32)>], w: f32, c: (u8, u8, u8)) {
    let k = dpi(canvas);
    let scaled: Vec<Vec<(f32, f32)>>;
    let (lines, w) = if k != 1.0 {
        scaled = lines
            .iter()
            .map(|l| l.iter().map(|&(x, y)| (x * k, y * k)).collect())
            .collect();
        (&scaled[..], w * k)
    } else {
        (lines, w)
    };
    let px = |x: i32, y: i32, w: i32| FRect::new(x as f32 / k, y as f32 / k, w as f32 / k, 1.0 / k);
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for l in lines {
        for &(x, y) in l {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 > x1 {
        return;
    }
    canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
    let half = w / 2.0;
    let seg_d = |px: f32, py: f32, a: (f32, f32), b: (f32, f32)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((px - a.0) * dx + (py - a.1) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (qx, qy) = (a.0 + dx * t - px, a.1 + dy * t - py);
        (qx * qx + qy * qy).sqrt()
    };
    let full = Color::RGBA(c.0, c.1, c.2, 255);
    for py in (y0 - half - 1.0).floor() as i32..=(y1 + half + 1.0).ceil() as i32 {
        // as corridas de cobertura cheia viram um retângulo só; só as
        // bordas vão pixel a pixel
        let mut run: Option<i32> = None;
        let xs = (x0 - half - 1.0).floor() as i32;
        let xe = (x1 + half + 1.0).ceil() as i32;
        for x in xs..=xe + 1 {
            let cov = if x > xe {
                0.0
            } else {
                let (cx, cy) = (x as f32 + 0.5, py as f32 + 0.5);
                let mut d = f32::MAX;
                for l in lines {
                    if l.len() == 1 {
                        d = d.min(seg_d(cx, cy, l[0], l[0]));
                    }
                    for s in l.windows(2) {
                        d = d.min(seg_d(cx, cy, s[0], s[1]));
                    }
                }
                (half + 0.5 - d).clamp(0.0, 1.0)
            };
            if cov >= 0.999 {
                run.get_or_insert(x);
                continue;
            }
            if let Some(start) = run.take() {
                canvas.set_draw_color(full);
                let _ = canvas.fill_rect(px(start, py, x - start));
            }
            if cov > 0.02 {
                canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, (cov * 255.0) as u8));
                let _ = canvas.fill_rect(px(x, py, 1));
            }
        }
    }
}

/// Um membro de uma [`blob`]: dois círculos `(x, y, raio)` ligados por lados
/// retos (os dois iguais = um disco).
pub type Limb = [(f32, f32, f32); 2];

/// A distância de um ponto à união dos membros, com as junções amaciadas
/// por `join`: negativa dentro da forma.
fn blob_dist(limbs: &[Limb], join: f32, x: f32, y: f32) -> f32 {
    let mut d = f32::MAX;
    for [a, b] in limbs {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((x - a.0) * dx + (y - a.1) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let one = (x - a.0 - dx * t).hypot(y - a.1 - dy * t) - (a.2 + (b.2 - a.2) * t);
        let h = ((join - (d - one).abs()) / join).max(0.0);
        d = d.min(one) - h * h * join / 4.0;
    }
    d
}

/// Uma forma orgânica (a carcaça de um controle): membros fundidos, com
/// degradê vertical e borda suave.
pub fn blob(
    canvas: &mut WindowCanvas,
    limbs: &[Limb],
    join: f32,
    (top, bottom): ((u8, u8, u8), (u8, u8, u8)),
    alpha: u8,
) {
    let k = dpi(canvas);
    let limbs: Vec<Limb> = limbs
        .iter()
        .map(|l| l.map(|(x, y, r)| (x * k, y * k, r * k)))
        .collect();
    let join = (join * k).max(0.01);
    let ends = || limbs.iter().flatten();
    let edge = |f: fn(&(f32, f32, f32)) -> f32| ends().map(f).fold(f32::MAX, f32::min);
    let (x0, y0) = (edge(|e| e.0 - e.2), edge(|e| e.1 - e.2));
    let (x1, y1) = (-edge(|e| -e.0 - e.2), -edge(|e| -e.1 - e.2));
    if x0 > x1 {
        return;
    }
    let pad = join / 4.0 + 1.0;
    let (xs, xe) = ((x0 - pad).floor() as i32, (x1 + pad).ceil() as i32);
    canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
    for py in (y0 - pad).floor() as i32..(y1 + pad).ceil() as i32 {
        let t = ((py as f32 + 0.5 - y0) / (y1 - y0)).clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        let c = (
            mix(top.0, bottom.0),
            mix(top.1, bottom.1),
            mix(top.2, bottom.2),
        );
        let mut x = xs;
        while x < xe {
            let d = blob_dist(&limbs, join, x as f32 + 0.5, py as f32 + 0.5);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            // Longe da borda dá para pular tudo que ela não alcança.
            let w = (((d.abs() - 1.5) * 0.8) as i32).max(1).min(xe - x);
            let a = (alpha as f32 * cov).round() as u8;
            if a > 0 {
                canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, a));
                let r = FRect::new(x as f32 / k, py as f32 / k, w as f32 / k, 1.0 / k);
                let _ = canvas.fill_rect(r);
            }
            x += w;
        }
    }
}

/// Um arco de círculo como poli-linha (ângulos em graus, sentido da tela).
pub fn arc(cx: f32, cy: f32, r: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let n = 10;
    (0..=n)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / n as f32).to_radians();
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Um quadrilátero cheio (os cantos em ordem), para formas giradas.
pub fn quad(canvas: &mut WindowCanvas, pts: [(f32, f32); 4], c: (u8, u8, u8, u8)) {
    canvas.set_blend_mode(sdl3::render::BlendMode::Blend);
    let col = FColor {
        r: c.0 as f32 / 255.0,
        g: c.1 as f32 / 255.0,
        b: c.2 as f32 / 255.0,
        a: c.3 as f32 / 255.0,
    };
    let verts = pts.map(|(x, y)| Vertex {
        position: FPoint::new(x, y),
        color: col,
        tex_coord: FPoint::new(0.0, 0.0),
    });
    let _ = canvas.render_geometry(&verts, None::<&Texture>, &[0i32, 1, 2, 0, 2, 3][..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_solid_run_is_exactly_the_fully_covered_pixels() {
        for s in [
            Shape::new(10.3, 7.6, 76.2, 76.2, 38.1),
            Shape::new(10.3, 7.6, 206.0, 70.4, 8.5),
            Shape::new(4.0, 4.0, 30.0, 12.0, 0.0),
            Shape::new(2.2, 2.2, 5.6, 5.6, 2.8),
        ] {
            for py in s.rows() {
                let (l, e) = s.solid(py);
                for px in s.x as i32 - 2..(s.x + s.w) as i32 + 3 {
                    let inside = (l..e).contains(&px);
                    let c = s.cover(px, py);
                    assert!(!inside || c > 0.99, "{px},{py}: {c}");
                    assert!(inside || c < 1.0, "{px},{py}: {c} fora do miolo");
                }
            }
        }
    }

    #[test]
    fn a_circle_is_soft_at_the_top_too() {
        let s = Shape::new(0.0, 0.0, 40.0, 40.0, 20.0);
        let soft = |n: i32| {
            (0..40)
                .filter(|&x| (0.01..0.99).contains(&s.cover(x, n)))
                .count()
        };
        assert!(soft(0) >= 6);
        // Igual deitado: a borda não depende da direção da varredura.
        for i in 0..40 {
            for j in 0..40 {
                assert!((s.cover(i, j) - s.cover(j, i)).abs() < 0.001);
            }
        }
    }

    #[test]
    fn a_limb_is_its_two_circles_and_the_space_between() {
        let limbs = [[(0.0, 0.0, 10.0), (100.0, 0.0, 10.0)]];
        let d = |x, y| blob_dist(&limbs, 0.01, x, y);
        assert!((d(50.0, 0.0) + 10.0).abs() < 0.01);
        assert!((d(50.0, 15.0) - 5.0).abs() < 0.01);
        assert!((d(-20.0, 0.0) - 10.0).abs() < 0.01);
    }
}
