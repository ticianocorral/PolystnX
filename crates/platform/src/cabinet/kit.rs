//! O lápis da interface: desenha nas medidas do desenho aprovado (janela de
//! 1280×800) e aplica a escala da tela por conta própria. Quem usa fala em
//! coordenadas do desenho; os retângulos de clique saem em pixels da área.

use super::ui_font::{self, Ui};
pub use super::ui_shapes::Limb;
use super::*;

/// A área dos desenhos chapados por cima do vidro (caderno e diálogos): cabe
/// inteira nele, no meio.
pub(super) const FLAT_W: f32 = 828.0;
pub(super) const FLAT_H: f32 = 650.0;

pub type Rgb = (u8, u8, u8);
/// A largura do vidro da TV no desenho.
pub const GLASS_W: f32 = 846.0;
/// Um retângulo nas medidas do desenho: x, y, largura, altura.
pub type Box4 = (f32, f32, f32, f32);

/// `0xRRGGBB` como as cores aparecem no desenho.
pub const fn hex(v: u32) -> Rgb {
    ((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const INK: Rgb = hex(0xf1ede6);
pub const TEXT: Rgb = hex(0xebe7e0);
pub const LABEL: Rgb = hex(0xa39d94);
pub const CAPTION: Rgb = hex(0x958f87);
pub const OFF: Rgb = hex(0x7d776f);
pub const TILE: Rgb = hex(0x1f1d1a);
pub const TILE_EDGE: Rgb = hex(0x2c2925);
pub const BTN_EDGE: Rgb = hex(0x34302b);
/// O azul da marca: destaque de seleção, relógio e botão principal.
pub const BLUE: Rgb = hex(0x4d86d6);
pub const BLUE_TEXT: Rgb = hex(0x9cc0f2);
pub const LED_GREEN: Rgb = hex(0x3ddc5a);

pub struct Pen<'a> {
    canvas: &'a mut WindowCanvas,
    font: &'a mut Fonts,
    images: &'a HashMap<u64, ImgTex>,
    ox: f32,
    oy: f32,
    k: f32,
    alpha: f32,
    /// A altura da área nas medidas do desenho.
    h: f32,
}

impl<'a> Pen<'a> {
    pub(super) fn new(
        canvas: &'a mut WindowCanvas,
        font: &'a mut Fonts,
        images: &'a HashMap<u64, ImgTex>,
        origin: (f32, f32),
        k: f32,
    ) -> Self {
        canvas.set_blend_mode(BlendMode::Blend);
        Pen {
            canvas,
            font,
            images,
            ox: origin.0,
            oy: origin.1,
            k,
            alpha: 1.0,
            h: 0.0,
        }
    }

    /// O mesmo lápis com a origem deslocada e a escala multiplicada.
    pub fn sub(&mut self, dx: f32, dy: f32, k: f32) -> Pen<'_> {
        let (ox, oy) = self.pt(dx, dy);
        Pen {
            canvas: self.canvas,
            font: self.font,
            images: self.images,
            ox,
            oy,
            k: self.k * k,
            alpha: self.alpha,
            h: self.h / k,
        }
    }

    /// A altura do vidro nas medidas do desenho (só no lápis do [`Screen`]).
    pub fn height(&self) -> f32 {
        self.h
    }

    /// Opacidade de tudo que vier depois (0..=1).
    pub fn set_alpha(&mut self, a: f32) {
        self.alpha = a.clamp(0.0, 1.0);
    }

    fn pt(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.k, self.oy + y * self.k)
    }

    fn c4(&self, c: Rgb, a: u8) -> (u8, u8, u8, u8) {
        (c.0, c.1, c.2, (a as f32 * self.alpha) as u8)
    }

    fn st(&self, st: Ui) -> Ui {
        let mut st = st;
        st.px *= self.k;
        if self.alpha < 1.0 {
            st = st.alpha((255.0 * self.alpha) as u8);
        }
        st
    }

    /// O retângulo de clique, em pixels da área.
    pub fn hit(&self, b: Box4) -> Rect {
        let (x, y) = self.pt(b.0, b.1);
        Rect::new(
            x.round() as i32,
            y.round() as i32,
            (b.2 * self.k).round().max(1.0) as u32,
            (b.3 * self.k).round().max(1.0) as u32,
        )
    }

    pub fn rr(&mut self, b: Box4, r: f32, c: Rgb) {
        self.rra(b, r, c, 255);
    }

    pub fn rra(&mut self, b: Box4, r: f32, c: Rgb, a: u8) {
        let (x, y) = self.pt(b.0, b.1);
        let c = self.c4(c, a);
        ui_shapes::round_rect(self.canvas, x, y, b.2 * self.k, b.3 * self.k, r * self.k, c);
    }

    pub fn border(&mut self, b: Box4, r: f32, bw: f32, edge: Rgb, fill: Rgb) {
        if self.alpha < 1.0 {
            // Duas camadas translúcidas somariam: só o miolo ao aparecer.
            return self.rr(b, r, fill);
        }
        let (x, y) = self.pt(b.0, b.1);
        ui_shapes::round_rect_border(
            self.canvas,
            x,
            y,
            b.2 * self.k,
            b.3 * self.k,
            r * self.k,
            (bw * self.k).max(1.0),
            (edge.0, edge.1, edge.2, 255),
            (fill.0, fill.1, fill.2, 255),
        );
    }

    pub fn grad(&mut self, b: Box4, r: f32, top: Rgb, bottom: Rgb) {
        if self.alpha < 1.0 {
            return self.rr(b, r, top);
        }
        let (x, y) = self.pt(b.0, b.1);
        ui_shapes::round_rect_vgradient(
            self.canvas,
            x,
            y,
            b.2 * self.k,
            b.3 * self.k,
            r * self.k,
            top,
            bottom,
        );
    }

    /// Uma linha horizontal de um pixel.
    pub fn rule(&mut self, x: f32, y: f32, w: f32, c: Rgb) {
        let (px, py) = self.pt(x, y);
        let c = self.c4(c, 255);
        self.canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, c.3));
        let _ = self.canvas.fill_rect(Rect::new(
            px.round() as i32,
            py.round() as i32,
            (w * self.k).round().max(1.0) as u32,
            1,
        ));
    }

    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: Rgb) {
        self.rr((cx - r, cy - r, 2.0 * r, 2.0 * r), r, c);
    }

    /// Um ponto de luz com halo (LED).
    pub fn led(&mut self, cx: f32, cy: f32, r: f32, c: Rgb) {
        for (g, a) in [(2.4, 28u8), (1.8, 45), (1.35, 80)] {
            let q = r * g;
            self.rra((cx - q, cy - q, 2.0 * q, 2.0 * q), q, c, a);
        }
        self.disc(cx, cy, r, c);
    }

    /// A sombra difusa sob um cartão.
    pub fn shadow(&mut self, b: Box4, r: f32, spread: f32, drop: f32, a: u8) {
        for i in 0..8 {
            let e = (8 - i) as f32 * spread / 8.0;
            self.rra(
                (b.0 - e, b.1 - e + drop, b.2 + 2.0 * e, b.3 + 2.0 * e),
                r + e,
                (0, 0, 0),
                a,
            );
        }
    }

    pub fn stroke(&mut self, lines: &[Vec<(f32, f32)>], w: f32, c: Rgb) {
        let lines: Vec<Vec<(f32, f32)>> = lines
            .iter()
            .map(|l| l.iter().map(|&(x, y)| self.pt(x, y)).collect())
            .collect();
        ui_shapes::stroke(self.canvas, &lines, w * self.k, c);
    }

    /// Uma forma orgânica: membros arredondados fundidos numa peça só, com
    /// degradê de cima para baixo.
    pub fn blob(&mut self, limbs: &[Limb], join: f32, shades: (Rgb, Rgb), a: u8) {
        let k = self.k;
        let limbs: Vec<Limb> = limbs
            .iter()
            .map(|l| {
                l.map(|(x, y, r)| {
                    let (x, y) = self.pt(x, y);
                    (x, y, r * k)
                })
            })
            .collect();
        let a = (a as f32 * self.alpha) as u8;
        ui_shapes::blob(self.canvas, &limbs, join * k, shades, a);
    }

    pub fn quad(&mut self, pts: [(f32, f32); 4], c: Rgb, a: u8) {
        let pts = pts.map(|(x, y)| self.pt(x, y));
        let c = self.c4(c, a);
        ui_shapes::quad(self.canvas, pts, c);
    }

    pub fn measure(&self, st: Ui, s: &str) -> f32 {
        ui_font::measure(self.st(st), s) / self.k
    }

    pub fn ellipsize(&self, st: Ui, s: &str, max_w: f32) -> String {
        ui_font::ellipsize(self.st(st), s, max_w * self.k)
    }

    pub fn wrap(&self, st: Ui, s: &str, max_w: f32) -> Vec<String> {
        ui_font::wrap(self.st(st), s, max_w * self.k)
    }

    /// Texto com o topo da linha em `top`; devolve a largura.
    pub fn text(&mut self, x: f32, top: f32, st: Ui, s: &str) -> f32 {
        let (x, y) = self.pt(x, top);
        let st = self.st(st);
        self.font.text(self.canvas, x, y, st, s) / self.k
    }

    /// Texto centrado na vertical em `mid`.
    pub fn mid(&mut self, x: f32, mid: f32, st: Ui, s: &str) -> f32 {
        let (x, y) = self.pt(x, mid);
        let st = self.st(st);
        self.font.text_mid(self.canvas, x, y, st, s) / self.k
    }

    /// Texto centrado nos dois eixos em (`cx`, `mid`).
    pub fn center(&mut self, cx: f32, mid: f32, st: Ui, s: &str) {
        let w = self.measure(st, s);
        self.mid(cx - w / 2.0, mid, st, s);
    }

    pub fn right(&mut self, right: f32, mid: f32, st: Ui, s: &str) -> f32 {
        let w = self.measure(st, s);
        self.mid(right - w, mid, st, s);
        w
    }

    /// A legenda em caixa alta, espaçada.
    pub fn caption(&mut self, x: f32, top: f32, s: &str) -> f32 {
        let st = Ui::new(11.0, CAPTION).semi().track(0.16);
        self.text(x, top, st, &s.to_uppercase());
        top + st.line_h()
    }

    pub fn image_size(&self, id: u64) -> Option<(f32, f32)> {
        self.images.get(&id).map(|i| (i.w as f32, i.h as f32))
    }

    /// A imagem inteira dentro da caixa, centrada, sem cortar. Devolve onde
    /// ela caiu.
    pub fn image(&mut self, id: u64, b: Box4) -> Option<Box4> {
        let (iw, ih) = self.image_size(id)?;
        let s = (b.2 / iw).min(b.3 / ih);
        let (w, h) = (iw * s, ih * s);
        let out = (b.0 + (b.2 - w) / 2.0, b.1 + (b.3 - h) / 2.0, w, h);
        let dst = self.hit(out);
        let alpha = self.alpha;
        self.images[&id].copy_faded(self.canvas, dst, alpha);
        Some(out)
    }

    /// Onde o conteúdo da imagem (sem as margens transparentes) cai em pé
    /// numa caixa: centrado, com o pé no fundo.
    pub fn standing(&self, id: u64, b: Box4) -> Option<Box4> {
        let (_, _, w, h) = self.images.get(&id)?.content;
        let (w, h) = (w.max(1) as f32, h.max(1) as f32);
        let s = (b.2 / w).min(b.3 / h);
        Some((b.0 + (b.2 - w * s) / 2.0, b.1 + b.3 - h * s, w * s, h * s))
    }

    /// O conteúdo da imagem esticado na caixa, com o brilho `light` (0..1).
    pub fn image_standing(&mut self, id: u64, b: Box4, light: f32) {
        let dst = self.hit(b);
        let alpha = self.alpha;
        if let Some(img) = self.images.get(&id) {
            let c = FColor::RGBA(light, light, light, alpha);
            img.copy_tinted(self.canvas, img.content, dst, c);
        }
    }

    /// A imagem inteira esticada na caixa, multiplicada por uma cor.
    pub fn image_tinted(&mut self, id: u64, b: Box4, c: Rgb, a: f32) {
        let dst = self.hit(b);
        let alpha = self.alpha * a;
        if let Some(img) = self.images.get(&id) {
            let f = |v: u8| v as f32 / 255.0;
            let c = FColor::RGBA(f(c.0), f(c.1), f(c.2), alpha);
            img.copy_tinted(self.canvas, (0, 0, img.w, img.h), dst, c);
        }
    }

    /// Um pedaço da imagem (em frações 0..1) esticado na caixa.
    pub fn image_part(&mut self, id: u64, part: Box4, b: Box4) {
        let dst = self.hit(b);
        if let Some(img) = self.images.get(&id) {
            let (w, h) = (img.w as f32, img.h as f32);
            let src = Rect::new(
                (part.0 * w) as i32,
                (part.1 * h) as i32,
                (part.2 * w).max(1.0) as u32,
                (part.3 * h).max(1.0) as u32,
            );
            img.copy_to(self.canvas, Some(src), dst);
        }
    }

    /// A imagem girada em torno do centro, com o CONTEÚDO dela (sem as
    /// margens transparentes) do tamanho pedido.
    pub fn image_spun(&mut self, id: u64, cx: f32, cy: f32, size: (f32, f32), deg: f32) {
        let (px, py) = self.pt(cx, cy);
        let k = self.k;
        if let Some(img) = self.images.get(&id) {
            let (x, y, w, h) = img.content;
            let (w0, h0) = (size.0 * k, size.1 * k);
            let dst = sdl3::render::FRect::new(px - w0 / 2.0, py - h0 / 2.0, w0, h0);
            img.copy_ex_to(
                self.canvas,
                Rect::new(x as i32, y as i32, w.max(1), h.max(1)),
                dst,
                deg as f64,
            );
        }
    }

    /// Uma tecla de plástico escuro, como as do queixo da TV.
    pub fn key(&mut self, b: Box4, r: f32) {
        self.rr((b.0, b.1 + 2.0, b.2, b.3), r, hex(0x060606));
        self.grad(b, r, hex(0x3d3936), hex(0x24211f));
        let inset = r * 0.7;
        self.rule(b.0 + inset, b.1, b.2 - 2.0 * inset, hex(0x5a5550));
    }

    /// O botão principal, azul.
    pub fn accent(&mut self, b: Box4, label: &str, key: &str) -> Rect {
        self.rr((b.0, b.1 + 2.0, b.2, b.3), 10.0, hex(0x1a3768));
        self.grad(b, 10.0, BLUE, hex(0x2a559c));
        self.rule(b.0 + 7.0, b.1 + 1.0, b.2 - 14.0, hex(0x86b0ec));
        let st = Ui::new(15.0, hex(0xf3f7ff)).semi();
        self.labelled(b, st, label, key);
        self.hit(b)
    }

    /// Um botão escuro com borda.
    pub fn soft(&mut self, b: Box4, label: &str, key: &str, enabled: bool) -> Rect {
        self.border(b, 10.0, 1.0, BTN_EDGE, TILE);
        let st = Ui::new(14.0, if enabled { TEXT } else { OFF });
        self.labelled(b, st, label, key);
        self.hit(b)
    }

    fn labelled(&mut self, b: Box4, st: Ui, label: &str, key: &str) {
        let cap = if key.is_empty() {
            0.0
        } else {
            self.keycap_w(key) + 10.0
        };
        let label = self.ellipsize(st, label, b.2 - 20.0 - cap);
        let w = self.measure(st, &label);
        let x = b.0 + (b.2 - w - cap) / 2.0;
        let mid = b.1 + b.3 / 2.0;
        self.mid(x, mid, st, &label);
        if !key.is_empty() {
            self.keycap(x + w + 10.0, mid, key);
        }
    }

    pub fn keycap_w(&self, key: &str) -> f32 {
        if key.chars().count() == 1 {
            return 20.0;
        }
        (self.measure(Ui::new(10.0, INK).bold(), key) + 10.0).max(20.0)
    }

    /// A tecla clara do controle: redonda com um sinal só, pílula com um
    /// nome. Devolve a largura.
    pub fn keycap(&mut self, x: f32, mid: f32, key: &str) -> f32 {
        const INK: Rgb = hex(0x1b1916);
        const CAP: Rgb = hex(0xe4dfd7);
        let w = self.keycap_w(key);
        self.rr((x, mid - 10.0, w, 20.0), 10.0, CAP);
        let cx = x + w / 2.0;
        match key {
            // Os dois sinais que a fonte não tem: SELECT e START.
            "⧉" => {
                for (o, fill) in [(-5.0, CAP), (-2.0, CAP)] {
                    self.border((cx + o, mid + o, 7.0, 7.0), 0.0, 1.0, INK, fill);
                }
            }
            // O direcional inteiro.
            "✚" => {
                self.rr((cx - 5.5, mid - 2.0, 11.0, 4.0), 1.0, INK);
                self.rr((cx - 2.0, mid - 5.5, 4.0, 11.0), 1.0, INK);
            }
            "☰" => {
                for dy in [-3.5, -0.5, 2.5] {
                    self.rr((cx - 4.0, mid + dy, 8.0, 1.0), 0.0, INK);
                }
            }
            _ => {
                let px = if w > 20.0 { 10.0 } else { 11.0 };
                self.center(cx, mid, Ui::new(px, INK).bold(), key);
            }
        }
        w
    }

    /// A largura que [`Pen::hints`] vai ocupar.
    pub fn hints_w(&self, items: &[(&[&str], &str)]) -> f32 {
        let st = Ui::new(12.0, INK);
        items
            .iter()
            .map(|(keys, what)| {
                let caps: f32 = keys.iter().map(|k| self.keycap_w(k) + 5.0).sum();
                caps + 1.0 + self.measure(st, what)
            })
            .sum::<f32>()
            + 18.0 * items.len().saturating_sub(1) as f32
    }

    /// Uma fileira de dicas de botão: `(teclas, o que fazem)`. Devolve o
    /// retângulo de cada dica, para o clique.
    pub fn hints(&mut self, x: f32, mid: f32, items: &[(&[&str], &str)]) -> Vec<Rect> {
        let mut out = Vec::new();
        let mut cx = x;
        for (keys, what) in items {
            let x0 = cx;
            for key in *keys {
                cx += self.keycap(cx, mid, key) + 5.0;
            }
            cx += 1.0;
            cx += self.mid(cx, mid, Ui::new(12.0, hex(0xb8b1a6)), what);
            out.push(self.hit((x0, mid - 14.0, cx - x0, 28.0)));
            cx += 18.0;
        }
        out
    }

    /// Os cantos de um retângulo girado `deg` graus em torno de `c`.
    pub fn rot_rect(b: Box4, c: (f32, f32), deg: f32) -> [(f32, f32); 4] {
        let (sn, cs) = deg.to_radians().sin_cos();
        [
            (b.0, b.1),
            (b.0 + b.2, b.1),
            (b.0 + b.2, b.1 + b.3),
            (b.0, b.1 + b.3),
        ]
        .map(|(x, y)| {
            let (dx, dy) = (x - c.0, y - c.1);
            (c.0 + dx * cs - dy * sn, c.1 + dx * sn + dy * cs)
        })
    }
}

impl Screen<'_> {
    /// O lápis sobre o vidro, nas medidas do desenho: `design_w` é a largura
    /// que o vidro tem nele (846).
    pub fn pen(&mut self, design_w: f32) -> Pen<'_> {
        let k = self.w as f32 / design_w;
        let h = self.h as f32 / k;
        let mut p = Pen::new(self.canvas, self.font, self.images, (0.0, 0.0), k);
        p.h = h;
        p
    }
}
