//! A TV sem sinal, a passagem da estante para o console e os buffers do vidro.

use super::scenes::{Side, Signal};
use super::*;

impl Cabinet {
    /// A passagem estante → console: o último quadro da estante, ainda no
    /// buffer do vidro, dissolve sobre a tela sem sinal. `t` 0..=1, 0 =
    /// estante inteira. O resto da janela já é o do jogo.
    pub fn present_shelf_fade(&mut self, level: f32, t: f32) {
        let alpha = 1.0 - t.clamp(0.0, 1.0);
        self.draw_scene(Signal::Static(level), Some(alpha), Side::Game);
        self.present_tube();
    }

    /// A TV sem sinal (console desligado ou nenhum jogo). `level` 1.0 = o
    /// clarão de ligar, 0.0 = o azul de repouso.
    pub fn present_static(&mut self, level: f32) {
        self.draw_scene(Signal::Static(level), None, Side::Game);
        self.present_tube();
    }

    /// [`Cabinet::present_static`] num BMP.
    pub fn capture_static_bmp(
        &mut self,
        level: f32,
        path: &std::path::Path,
    ) -> Result<(), PlatformError> {
        self.capture(path, |c| {
            c.draw_scene(Signal::Static(level), None, Side::Game)
        })
    }

    /// Drive the panel's cartridge slot animation (plan revision: "a
    /// animação deveria estar onde está o cartucho durante a gameplay, não
    /// uma transição"). `Some((t, ejecting))` animates the cartridge art in
    /// the panel's own cartridge block — `t` 0.0..=1.0 progress, `ejecting`
    /// mirrors the motion (see `draw_panel_slot`); every `present_static`/
    /// gameplay frame while this is set draws that progress. `None` is the
    /// resting state — the cartridge seated in the slot, which is also what
    /// `set_panel` starts with. A no-op before `set_panel`; `runner`'s two
    /// animation functions are the only callers.
    /// Captura o backbuffer corrente (headless diagnostic): o que quer que
    /// o último `present_*` tenha composto — modal incluído.
    pub fn capture_screen_bmp(&mut self, path: &std::path::Path) -> Result<(), PlatformError> {
        self.canvas
            .read_pixels(None::<Rect>)
            .and_then(|s| s.save_bmp(path))
            .map_err(|e| PlatformError::Sdl(e.to_string()))
    }

    pub fn set_cartridge_motion(&mut self, motion: Option<(f32, bool)>) {
        if let Some(panel) = &mut self.panel {
            panel.cartridge_motion = motion;
        }
    }
    /// A animação do memory card deslizando no slot (mesmo formato do
    /// cartridge_motion: `(t, inserindo)`, t 0..1).
    pub fn set_card_motion(&mut self, motion: Option<(f32, bool)>) {
        if let Some(panel) = &mut self.panel {
            panel.card_motion = motion;
        }
    }

    /// A estante surgindo sobre a tela sem sinal ao sair de um jogo:
    /// `shelf_alpha` sobe de 0 a 1 nos primeiros quadros.
    pub fn frame_shelf_fade_in<F: FnOnce(&mut Screen)>(
        &mut self,
        bg: (u8, u8, u8),
        draw: F,
        static_level: f32,
        shelf_alpha: f32,
    ) {
        self.paint_glass((bg.0, bg.1, bg.2, 255), draw);
        let alpha = shelf_alpha.clamp(0.0, 1.0);
        self.draw_scene(Signal::Static(static_level), Some(alpha), Side::Shelf);
        self.present_tube();
    }

    /// Fill the noise texture for the current window size at `level` (1.0 =
    /// full blizzard, 0.0 = a dim near-still hiss); leaves it in `noise_tex`.
    pub(super) fn update_noise_tex(&mut self, level: f32) {
        const NW: u32 = 320;
        const NH: u32 = 240;
        // The hiss regenerates at ~30Hz (and whenever the level moves) —
        // 60Hz of fresh 307KB noise + texture upload is invisible busywork.
        let now = Instant::now();
        if let Some((t, l)) = self.noise_stamp {
            if now.duration_since(t) < Duration::from_millis(30) && (l - level).abs() < 0.005 {
                return;
            }
        }
        self.noise_stamp = Some((now, level));
        self.ensure_noise_tex(NW, NH);
        // Sem sinal na entrada composta = a tela azul famosa da TV ("AV 1").
        // O level ainda governa o brilho: os bursts de power piscam a tela
        // mais clara antes de assentar no azul escuro de repouso.
        {
            let Self { noise, .. } = &mut *self;
            if noise.len() != (NW * NH * 4) as usize {
                *noise = vec![0u8; (NW * NH * 4) as usize];
            }
            let k = level.clamp(0.0, 1.0);
            // Azul de AV: quase nada de vermelho, verde pela metade.
            let (r, g, b) = (8u32, 32u32, (60.0 + 140.0 * k) as u32);
            let px = [r as u8, g as u8, b.min(255) as u8, 255];
            for p in noise.as_chunks_mut::<4>().0 {
                *p = px;
            }
        }
        let nt = self.noise_tex.as_mut().unwrap();
        let _ = nt.tex.update(None, &self.noise, (NW * 4) as usize);
    }

    /// Uma imagem ampliada dentro da TV, inteira, com o botão de voltar
    /// embaixo. Devolve o botão em coordenadas do vidro (o clique passa por
    /// `hit_screen_point`).
    pub fn frame_image_zoom(&mut self, id: u64, label: &str) -> Rect {
        let mut btn = Rect::new(0, 0, 1, 1);
        self.paint_glass((21, 18, 15, 255), |d| {
            let mut p = d.pen(GLASS_W);
            let h = p.height();
            let w = GLASS_W - 120.0;
            if let Some(b) = p.image(id, (60.0, 36.0, w, h - 116.0)) {
                p.shadow(b, 2.0, 18.0, 8.0, 14);
                p.image(id, b);
            }
            btn = p.soft(
                (GLASS_W / 2.0 - 80.0, h - 66.0, 160.0, 40.0),
                label,
                "B",
                true,
            );
        });
        self.draw_scene(Signal::None, Some(1.0), Side::Shelf);
        self.present_tube();
        btn
    }

    pub(super) fn ensure_screen_tex(&mut self, w: u32, h: u32) {
        // Em tela Retina o buffer do tubo tem os pixels físicos (o desenho
        // dentro dele roda em escala 2, ver `paint_2d_avail`).
        let k = self.canvas.scale().0.max(1.0);
        let (w, h) = ((w as f32 * k).round() as u32, (h as f32 * k).round() as u32);
        if matches!(&self.screen_tex, Some(s) if s.w == w && s.h == h) {
            return;
        }
        let mut tex = self
            .canvas
            .create_texture_target(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
            .expect("create screen target");
        tex.set_scale_mode(SdlScaleMode::Linear);
        // So `frame_2d_fade_in`'s vertex alpha can blend it over the snow.
        tex.set_blend_mode(BlendMode::Blend);
        self.screen_tex = Some(SizedTex { tex, w, h });
    }

    pub(super) fn ensure_noise_tex(&mut self, w: u32, h: u32) {
        if matches!(&self.noise_tex, Some(s) if s.w == w && s.h == h) {
            return;
        }
        let mut tex = self
            .canvas
            .create_texture_streaming(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
            .expect("create noise texture");
        tex.set_scale_mode(SdlScaleMode::Linear);
        self.noise_tex = Some(SizedTex { tex, w, h });
    }
}
