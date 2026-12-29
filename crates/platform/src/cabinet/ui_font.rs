//! Texto proporcional do acabamento novo: a Inter (Regular, SemiBold e
//! Bold), rasterizada com o fontdue sob demanda — um glifo vira uma
//! textura branca com a cobertura no alpha, guardada por (letra, tamanho,
//! peso) e tingida na hora de desenhar. As medidas seguem o CSS do
//! protótipo: `top` é o topo da caixa de linha com `line-height: normal`.
//!
//! O atlas monoespaçado de antes continua aqui dentro (`Fonts` derefere
//! para ele): telas que ainda não passaram pelo acabamento seguem iguais.

use std::collections::HashMap;
use std::sync::OnceLock;

use sdl3::pixels::PixelFormat as SdlFormat;
use sdl3::rect::Rect;
use sdl3::render::{BlendMode, ScaleMode as SdlScaleMode, Texture, WindowCanvas};

use super::Tex;

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");
const BOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-Bold.ttf");
/// A VT323: os dígitos de visor/terminal do protótipo (o relógio da
/// sessão e os números do canal da TV).
const VT323: &[u8] = include_bytes!("../../assets/fonts/VT323-Regular.ttf");

/// Métricas verticais da Inter (hhea), em em.
const ASCENT: f32 = 0.968_75;
const DESCENT: f32 = 0.242_187_5;
/// `line-height: normal` da Inter.
pub const LINE: f32 = ASCENT + DESCENT;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Weight {
    Regular,
    SemiBold,
    Bold,
    /// Não é um peso da Inter: é a VT323, a fonte de visor.
    Lcd,
}

/// Um estilo de texto do protótipo: tamanho em px, peso, cor e
/// `letter-spacing` em em.
#[derive(Clone, Copy, Debug)]
pub struct Ui {
    pub px: f32,
    pub weight: Weight,
    pub color: (u8, u8, u8),
    pub alpha: u8,
    pub track: f32,
    /// Inclinação de itálico (fração da altura), 0 = reto.
    pub slant: f32,
}

impl Ui {
    pub const fn new(px: f32, color: (u8, u8, u8)) -> Self {
        Self {
            px,
            weight: Weight::Regular,
            color,
            alpha: 255,
            track: 0.0,
            slant: 0.0,
        }
    }
    pub const fn semi(mut self) -> Self {
        self.weight = Weight::SemiBold;
        self
    }
    pub const fn bold(mut self) -> Self {
        self.weight = Weight::Bold;
        self
    }
    /// Na VT323 (dígitos de visor), no lugar da Inter.
    pub const fn lcd(mut self) -> Self {
        self.weight = Weight::Lcd;
        self
    }
    pub const fn track(mut self, em: f32) -> Self {
        self.track = em;
        self
    }
    pub const fn italic(mut self) -> Self {
        self.slant = 0.2;
        self
    }
    pub const fn alpha(mut self, a: u8) -> Self {
        self.alpha = a;
        self
    }
    /// Altura da caixa de linha (`line-height: normal`).
    pub fn line_h(&self) -> f32 {
        self.px * metrics(self.weight).1
    }
}

fn faces() -> &'static [fontdue::Font; 4] {
    static FACES: OnceLock<[fontdue::Font; 4]> = OnceLock::new();
    FACES.get_or_init(|| {
        let load = |b: &[u8]| {
            fontdue::Font::from_bytes(b, fontdue::FontSettings::default())
                .expect("fonte embutida é uma TTF válida")
        };
        [load(REGULAR), load(SEMIBOLD), load(BOLD), load(VT323)]
    })
}

/// (ascendente, `line-height: normal`) em em: as constantes da Inter, ou
/// as da tabela da VT323.
fn metrics(w: Weight) -> (f32, f32) {
    match w {
        Weight::Lcd => {
            static LCD: OnceLock<(f32, f32)> = OnceLock::new();
            *LCD.get_or_init(|| {
                face(Weight::Lcd)
                    .horizontal_line_metrics(1.0)
                    .map(|m| (m.ascent, m.new_line_size))
                    .unwrap_or((ASCENT, LINE))
            })
        }
        _ => (ASCENT, LINE),
    }
}

fn face(w: Weight) -> &'static fontdue::Font {
    &faces()[match w {
        Weight::Regular => 0,
        Weight::SemiBold => 1,
        Weight::Bold => 2,
        Weight::Lcd => 3,
    }]
}

/// Quartos de pixel: a chave do tamanho no cache.
fn size_key(px: f32) -> u16 {
    (px * 4.0).round().clamp(1.0, 4000.0) as u16
}

/// Troca o que a Inter não tem por algo próximo.
fn map_char(ch: char) -> char {
    let has = |c: char| faces()[0].lookup_glyph_index(c) != 0;
    match ch {
        '\u{3000}' => ' ',
        c if c.is_ascii() || has(c) => c,
        '▴' | '▲' if has('▲') => '▲',
        '▾' | '▼' if has('▼') => '▼',
        '◀' | '◂' if has('◀') => '◀',
        '▶' | '▸' if has('▶') => '▶',
        '▴' | '▲' => '^',
        '▾' | '▼' => 'v',
        '◀' | '◂' => '<',
        '▶' | '▸' => '>',
        '⧉' | '☰' => '=',
        c => c,
    }
}

/// Largura de `s` no estilo `st`, em px (com o `letter-spacing` depois de
/// cada letra, como o CSS).
pub fn measure(st: Ui, s: &str) -> f32 {
    let f = face(st.weight);
    let px = size_key(st.px) as f32 / 4.0;
    let mut w = 0.0;
    let mut prev: Option<char> = None;
    for ch in s.chars().map(map_char) {
        if let Some(p) = prev {
            w += f.horizontal_kern(p, ch, px).unwrap_or(0.0);
        }
        w += f.metrics(ch, px).advance_width + st.track * px;
        prev = Some(ch);
    }
    w
}

/// Corta `s` com reticências até caber em `max_w`.
pub fn ellipsize(st: Ui, s: &str, max_w: f32) -> String {
    if measure(st, s) <= max_w {
        return s.to_string();
    }
    let mut out: Vec<char> = s.chars().collect();
    while !out.is_empty() {
        out.pop();
        let t: String = out.iter().collect::<String>().trim_end().to_string() + "…";
        if measure(st, &t) <= max_w {
            return t;
        }
    }
    "…".to_string()
}

/// Quebra `s` em linhas de no máximo `max_w` px (quebras de linha do texto
/// respeitadas; palavra maior que a linha é cortada por letra).
pub fn wrap(st: Ui, s: &str, max_w: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for para in s.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let cand = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if measure(st, &cand) <= max_w {
                line = cand;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let mut piece = String::new();
            for ch in word.chars() {
                piece.push(ch);
                if measure(st, &piece) > max_w && piece.chars().count() > 1 {
                    piece.pop();
                    lines.push(std::mem::take(&mut piece));
                    piece.push(ch);
                }
            }
            line = piece;
        }
        lines.push(line);
    }
    lines
}

struct Glyph {
    tex: Option<Tex>,
    w: u32,
    h: u32,
    xmin: i32,
    ymin: i32,
}

/// As fontes do cabinet: o atlas monoespaçado antigo (via `Deref`) e o
/// cache de glifos da Inter. Mora no `Cabinet`, antes do `canvas`, para as
/// texturas caírem antes do renderer.
pub struct Fonts {
    mono: Tex,
    glyphs: HashMap<(char, u16, Weight), Glyph>,
}

impl std::ops::Deref for Fonts {
    type Target = Texture;
    fn deref(&self) -> &Texture {
        &self.mono
    }
}

impl std::ops::DerefMut for Fonts {
    fn deref_mut(&mut self) -> &mut Texture {
        &mut self.mono
    }
}

impl Fonts {
    pub(super) fn new(mono: Tex) -> Self {
        Self {
            mono,
            glyphs: HashMap::new(),
        }
    }

    fn glyph(&mut self, canvas: &mut WindowCanvas, ch: char, key: u16, w: Weight) -> &Glyph {
        self.glyphs.entry((ch, key, w)).or_insert_with(|| {
            let (m, cov) = face(w).rasterize(ch, key as f32 / 4.0);
            let tex = if m.width == 0 || m.height == 0 {
                None
            } else {
                let mut rgba = Vec::with_capacity(cov.len() * 4);
                for v in cov {
                    rgba.extend_from_slice(&[255, 255, 255, v]);
                }
                canvas
                    .texture_creator()
                    .create_texture_static(SdlFormat::RGBA32, m.width as u32, m.height as u32)
                    .ok()
                    .map(Tex::new)
                    .and_then(|mut t| {
                        t.update(None, &rgba, m.width * 4).ok()?;
                        t.set_blend_mode(BlendMode::Blend);
                        t.set_scale_mode(SdlScaleMode::Nearest);
                        Some(t)
                    })
            };
            Glyph {
                tex,
                w: m.width as u32,
                h: m.height as u32,
                xmin: m.xmin,
                ymin: m.ymin,
            }
        })
    }

    /// Desenha `s` com a linha de base em `baseline`. Devolve a largura.
    pub fn draw_baseline(
        &mut self,
        canvas: &mut WindowCanvas,
        x: f32,
        baseline: f32,
        st: Ui,
        s: &str,
    ) -> f32 {
        // Em tela Retina o canvas está em escala 2: o glifo é rasterizado
        // no tamanho físico e desenhado de volta em coordenadas lógicas.
        let k = canvas.scale().0.max(1.0);
        let key = size_key(st.px);
        let px = key as f32 / 4.0;
        let rkey = size_key(st.px * k);
        let f = face(st.weight);
        let mut pen = x;
        let mut prev: Option<char> = None;
        let by = (baseline * k).round() as i32;
        for ch in s.chars().map(map_char) {
            if let Some(p) = prev {
                pen += f.horizontal_kern(p, ch, px).unwrap_or(0.0);
            }
            let adv = f.metrics(ch, px).advance_width;
            let gx = (pen * k).round() as i32;
            let g = self.glyph(canvas, ch, rkey, st.weight);
            let (gw, gh, xmin, ymin) = (g.w, g.h, g.xmin, g.ymin);
            if let Some(tex) = self
                .glyphs
                .get_mut(&(ch, rkey, st.weight))
                .and_then(|g| g.tex.as_mut())
            {
                tex.set_color_mod(st.color.0, st.color.1, st.color.2);
                tex.set_alpha_mod(st.alpha);
                let dst = Rect::new(gx + xmin, by - ymin - gh as i32, gw, gh);
                if st.slant == 0.0 {
                    let d = sdl3::render::FRect::new(
                        dst.x() as f32 / k,
                        dst.y() as f32 / k,
                        gw as f32 / k,
                        gh as f32 / k,
                    );
                    let _ = canvas.copy(tex, None, d);
                } else {
                    // itálico: o quadrilátero do glifo inclinado (o topo
                    // anda para a direita em proporção à altura)
                    let sk = |y: i32| (by - y) as f32 * st.slant;
                    let (l, r) = (dst.x() as f32, dst.right() as f32);
                    let (t, b) = (dst.y(), dst.bottom());
                    // a geometria não usa o color mod da textura: a cor vai
                    // no vértice
                    let ink = sdl3::pixels::FColor::RGBA(
                        st.color.0 as f32 / 255.0,
                        st.color.1 as f32 / 255.0,
                        st.color.2 as f32 / 255.0,
                        st.alpha as f32 / 255.0,
                    );
                    let v = |x: f32, y: i32, u: f32, w: f32| sdl3::render::Vertex {
                        position: sdl3::render::FPoint::new((x + sk(y)) / k, y as f32 / k),
                        color: ink,
                        tex_coord: sdl3::render::FPoint::new(u, w),
                    };
                    let verts = [
                        v(l, t, 0.0, 0.0),
                        v(r, t, 1.0, 0.0),
                        v(r, b, 1.0, 1.0),
                        v(l, b, 0.0, 1.0),
                    ];
                    let _ =
                        canvas.render_geometry(&verts, Some(&**tex), &[0i32, 1, 2, 0, 2, 3][..]);
                }
            }
            pen += adv + st.track * px;
            prev = Some(ch);
        }
        pen - x
    }

    /// Desenha `s` com o topo da caixa de linha (`line-height: normal`) em
    /// `top`. Devolve a largura.
    pub fn text(&mut self, canvas: &mut WindowCanvas, x: f32, top: f32, st: Ui, s: &str) -> f32 {
        self.draw_baseline(canvas, x, top + metrics(st.weight).0 * st.px, st, s)
    }

    /// Centrado na vertical em `mid` (como um item de flexbox centrado).
    pub fn text_mid(
        &mut self,
        canvas: &mut WindowCanvas,
        x: f32,
        mid: f32,
        st: Ui,
        s: &str,
    ) -> f32 {
        let top = mid - st.line_h() / 2.0;
        self.text(canvas, x, top, st, s)
    }

    /// Centrado no retângulo nos dois eixos.
    pub fn text_in(&mut self, canvas: &mut WindowCanvas, r: Rect, st: Ui, s: &str) -> f32 {
        let w = measure(st, s);
        let x = r.x() as f32 + (r.width() as f32 - w) / 2.0;
        self.text_mid(canvas, x, r.y() as f32 + r.height() as f32 / 2.0, st, s)
    }

    /// Alinhado à direita em `right`, centrado em `mid`.
    pub fn text_right(
        &mut self,
        canvas: &mut WindowCanvas,
        right: f32,
        mid: f32,
        st: Ui,
        s: &str,
    ) -> f32 {
        let w = measure(st, s);
        self.text_mid(canvas, right - w, mid, st, s)
    }

    /// Texto quebrado em `max_w`, uma linha a cada `line_h` px (0 = normal).
    /// Devolve o y logo abaixo da última linha.
    #[allow(clippy::too_many_arguments)]
    pub fn wrapped(
        &mut self,
        canvas: &mut WindowCanvas,
        x: f32,
        top: f32,
        max_w: f32,
        line_h: f32,
        st: Ui,
        s: &str,
    ) -> f32 {
        let lh = if line_h > 0.0 { line_h } else { st.line_h() };
        let mut y = top;
        for line in wrap(st, s, max_w) {
            self.text_mid(canvas, x, y + lh / 2.0, st, &line);
            y += lh;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_grows_with_text_and_tracking() {
        let st = Ui::new(13.0, (255, 255, 255));
        let a = measure(st, "released");
        assert!(a > 40.0 && a < 70.0, "{a}");
        assert!(measure(st.track(0.16), "released") > a + 10.0);
        assert!(measure(st.bold(), "released") > a);
    }

    #[test]
    fn glyph_coverage() {
        // o que as telas usam precisa existir na Inter (ou ter troca)
        for c in ['▲', '▼', '◀', '▶', '‹', '›', '★', '…', '−', '—'] {
            assert_ne!(faces()[0].lookup_glyph_index(c), 0, "{c}");
        }
        assert_eq!(map_char('▴'), '▲');
        // a VT323 tem os dígitos do visor
        for c in "0123456789:".chars() {
            assert_ne!(face(Weight::Lcd).lookup_glyph_index(c), 0, "{c}");
        }
        let (asc, line) = metrics(Weight::Lcd);
        assert!(asc > 0.5 && line >= asc, "{asc} {line}");
    }

    #[test]
    fn wrap_respects_width_and_breaks() {
        let st = Ui::new(13.0, (0, 0, 0));
        let lines = wrap(st, "Usar a bomba no segundo braço do chefe\nok", 120.0);
        assert!(lines.len() >= 3);
        assert_eq!(lines.last().unwrap(), "ok");
        for l in &lines {
            assert!(measure(st, l) <= 120.0, "{l}");
        }
    }

    #[test]
    fn ellipsize_fits() {
        let st = Ui::new(13.0, (0, 0, 0));
        let t = ellipsize(st, "Contra III - The Alien Wars", 80.0);
        assert!(t.ends_with('…'));
        assert!(measure(st, &t) <= 80.0);
    }
}
