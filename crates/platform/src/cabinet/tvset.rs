//! A TV do gabinete: botões físicos do queixo (POWER, VOL-/VOL+), o estado
//! ligada/desligada com a animação do tubo (aquece, colapsa, vidro morto),
//! o volume e o OSD de barrinhas. Portado do SixteeN — sem o seletor de
//! canal: o PolyStnX entra pela entrada AV, então não há CH.

use super::kit::*;
use super::*;

/// O menu OSD fecha sozinho depois disso sem mexer.
const MENU_IDLE: Duration = Duration::from_secs(6);
/// Passo de cada toque de VOL-/VOL+ no menu (escala 0..100).
const MENU_STEP: u8 = 5;

/// O comprimento das fases do tubo em frames (60fps: o warm-up leva ~2s
/// como um tubo de verdade, o colapso é rápido — ~0.4s).
const TV_WARM_FRAMES: u32 = 90;
const TV_COLLAPSE_FRAMES: u32 = 30;

/// Um controle físico do queixo da TV (ver `Cabinet::hit_tv_controls`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TvControl {
    Power,
    VolUp,
    VolDown,
    /// O menu OSD de imagem (brilho, contraste, cor, nitidez).
    Menu,
}

/// Os rects clicáveis do queixo da TV, registrados a cada frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TvChinControls {
    pub vol_down: Rect,
    pub vol_up: Rect,
    pub power: Rect,
    pub menu: Rect,
}

impl TvChinControls {
    /// Todos fora da tela — o "sem controles" (queixo curto demais).
    pub fn offscreen() -> TvChinControls {
        let no = Rect::new(-100, -100, 1, 1);
        TvChinControls {
            vol_down: no,
            vol_up: no,
            power: no,
            menu: no,
        }
    }
}

/// O estado da animação da TV ligando/desligando (`None` = ligada).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TvPower {
    /// Ligando: um instante de tubo escuro e a imagem sobe do preto,
    /// ganhando brilho (sem janela abrindo).
    Warming { frames: u32 },
    /// Desligando: a imagem esmaga numa linha clara, a linha encolhe num
    /// ponto e o ponto some devagar (a persistência do fósforo).
    Collapsing { frames: u32 },
    /// Desligada: vidro quase preto com reflexo, controles do queixo vivos.
    Off,
}

/// O que a fase do tubo manda desenhar NO VIDRO neste frame.
pub enum TvPhase {
    /// Ligada: o sinal que o caminho já desenha.
    On,
    /// Desligada: o vidro morto por cima de tudo.
    Dead,
    /// Desligando (`t` de 0 a 1): a imagem esmagada -> linha -> ponto.
    Collapse { t: f32 },
    /// Ligando (`t` de 0 a 1): o tubo escuro e a imagem subindo do preto.
    WarmUp { t: f32 },
}

/// O nome "PolyStnX" da frente da TV (arte pronta, RGBA vazado, gerada por
/// `examples/gen_brand.rs`) — embutida e registrada no mapa de imagens no
/// primeiro frame; o queixo a desenha ao lado do símbolo.
pub(super) const BRAND_LOGO_ID: u64 = u64::MAX - 20;
const BRAND_LOGO_W: u32 = 272;
const BRAND_LOGO_H: u32 = 79;
const BRAND_LOGO_RGBA: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/src/assets/brand_polystnx.rgba"
));

/// Um disco com alpha em coordenadas absolutas — o halo do afterglow do
/// tubo (usado pelo vidro da fase, estático e gameplay).
pub(super) fn disco_alpha(
    canvas: &mut WindowCanvas,
    cx: i32,
    cy: i32,
    r: i32,
    c: (u8, u8, u8, u8),
) {
    canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, c.3));
    for dy in -r..=r {
        let dx = ((r * r - dy * dy) as f32).sqrt().round() as i32;
        let _ = canvas.fill_rect(Rect::new(cx - dx, cy + dy, (dx * 2) as u32, 1));
    }
}

/// O alpha do reflexo diagonal na faixa `e` (0..26) — a mesma escada de
/// [`reflection_alpha`].
fn reflection_alpha(e: i32, base: u8) -> u8 {
    match e {
        0..=3 => base,
        4..=18 => base / 2,
        _ => base / 4,
    }
}

/// O vidro morto (`TvPhase::Dead`) já composto em RGBA32 opaco, `w`x`h`:
/// as linhas do gradiente quase preto e o reflexo diagonal misturado por
/// cima (`src*a + dst*(1-a)`, arredondado como a GPU faz). Pixel a pixel
/// o que o desenho direto fazia com ~600 `fill_rect` + milhares
/// de retângulos 1x1 por quadro — o frame vivo sobe isto UMA vez numa
/// textura ([`DeadGlass`]) e só copia.
pub(super) fn dead_glass_rgba(w: u32, h: u32) -> Vec<u8> {
    let (sw, sh) = (w as i32, h as i32);
    let mut px = vec![0u8; (w * h * 4) as usize];
    for row in 0..sh {
        let t = row as f32 / sh as f32;
        let v = 5.0 + 3.0 * t;
        let c = [v as u8, v as u8, (v + 1.0) as u8, 255];
        let base = (row * sw * 4) as usize;
        for p in px[base..base + (sw * 4) as usize].as_chunks_mut::<4>().0 {
            p.copy_from_slice(&c);
        }
    }
    // O reflexo: cada (i, e) cai num pixel distinto (x fixa i, y fixa e),
    // então nenhum pixel recebe duas misturas — como no desenho direto.
    let len = (sw / 3).min(sh / 2);
    let esp = 26i32;
    for i in 0..len {
        for e in 0..esp {
            let (x, y) = (i, sh / 4 + esp - i - e);
            if x < 0 || x >= sw || y < 0 || y >= sh {
                continue;
            }
            let a = reflection_alpha(e, 5) as u32;
            if a == 0 {
                continue;
            }
            let o = ((y * sw + x) * 4) as usize;
            for ch in &mut px[o..o + 3] {
                let d = *ch as u32;
                *ch = ((255 * a + d * (255 - a) + 127) / 255) as u8;
            }
        }
    }
    px
}

/// O vidro morto pronto numa textura, refeita só quando o tamanho do tubo
/// muda — é tudo de que ele depende (cores e reflexo são constantes; a
/// posição entra só no `copy`). Textura estática, não render target:
/// sobrevive a um reset dos alvos do renderer.
pub(super) struct DeadGlass {
    pub size: (u32, u32),
    pub tex: Tex,
}

/// O menu de imagem dos anos 90: letras verdes de visor, o item em ajuste
/// aceso e os outros apagados, cada um com a barrinha de segmentos e o
/// número. `p` está nas medidas do vidro (846 de largura).
fn draw_picture_menu(p: &mut Pen, picture: Picture, selected: usize) {
    const DIM: Rgb = (44, 168, 72);
    const SEGS: i32 = 20;
    let x = 70.0;
    // A placa escura atrás: verde sobre um jogo claro não se lê.
    p.rra((x - 22.0, 46.0, 596.0, 290.0), 6.0, (0, 0, 0), 165);
    osd_text(p, x, 62.0, 44.0, OSD_GREEN, tr!("PICTURE", "IMAGEM"));
    let mut y = 118.0;
    for item in 0..Picture::ITEMS {
        let on = item == selected;
        let c = if on { OSD_GREEN } else { DIM };
        let mark = if on { "> " } else { "  " };
        osd_text(p, x, y, 34.0, c, &format!("{mark}{}", Picture::label(item)));
        let v = picture.get(item);
        let lit = (v as i32 * SEGS + 50) / 100;
        for s in 0..SEGS {
            let c = if s < lit { c } else { (20, 34, 22) };
            p.rr((x + 220.0 + s as f32 * 14.0, y + 9.0, 11.0, 18.0), 0.0, c);
        }
        let nx = x + 230.0 + SEGS as f32 * 14.0;
        osd_text(p, nx, y, 34.0, c, &format!("{v:3}"));
        y += 42.0;
    }
    osd_text(
        p,
        x,
        y + 10.0,
        24.0,
        DIM,
        tr!(
            "MENU: next   VOL -/+: adjust",
            "MENU: próximo   VOL -/+: ajusta"
        ),
    );
}

/// As barrinhas do volume no pé do vidro, na mesma letra do "AV 1".
fn draw_volume_osd(p: &mut Pen, volume: u8) {
    const TOTAL: u8 = 16;
    let (x, y) = (150.0, 510.0);
    p.rra((x - 22.0, y - 10.0, 596.0, 66.0), 6.0, (0, 0, 0), 150);
    osd_text(p, x, y, 44.0, OSD_GREEN, "VOLUME");
    let bx = x + 130.0;
    for i in 0..TOTAL {
        let c = if i < volume { OSD_GREEN } else { (20, 34, 22) };
        p.rr((bx + i as f32 * 23.0, y + 9.0, 14.0, 28.0), 0.0, c);
    }
    if volume >= TOTAL {
        osd_text(p, bx + 382.0, y, 44.0, OSD_GREEN, "MAX");
    }
}

impl Cabinet {
    /// A TV está ligada (ou virando)? `false` no `Off`/`Collapsing`.
    pub fn tv_on(&self) -> bool {
        !matches!(
            self.tv_power,
            Some(TvPower::Off) | Some(TvPower::Collapsing { .. })
        )
    }

    /// Uma transição do tubo em curso (aquecer/colapsar) — contada em
    /// quadros, então quem pace pelo ritmo ocioso segura os 60 Hz até ela
    /// acabar.
    pub(super) fn tv_transitioning(&self) -> bool {
        matches!(
            self.tv_power,
            Some(TvPower::Warming { .. } | TvPower::Collapsing { .. })
        )
    }

    /// Ligar/desligar: dispara o warm-up (ponto -> linha -> raster abrindo,
    /// ~2s) ou o colapso (imagem -> linha -> ponto -> afterglow, ~0.4s).
    /// Chamar de novo no meio de uma animação reinicia a fase oposta.
    pub fn toggle_tv_power(&mut self) {
        if !self.tv_on() {
            self.tube.schedule_ticks();
        }
        self.tv_power = Some(match self.tv_power {
            Some(TvPower::Off) | Some(TvPower::Collapsing { .. }) => TvPower::Warming { frames: 0 },
            None | Some(TvPower::Warming { .. }) => TvPower::Collapsing { frames: 0 },
        });
    }

    /// Volume da TV, 0..=16 — o jogo multiplica a amostra dele por isso.
    pub fn volume(&self) -> u8 {
        self.volume
    }

    /// Ajusta o volume (VOL-/VOL+; cada clique 1 de 16) e acende o OSD de
    /// barrinhas por 2s.
    pub fn nudge_volume(&mut self, delta: i32) {
        let v = self.volume as i32 + delta;
        self.volume = v.clamp(0, 16) as u8;
        self.volume_osd_until = Some(Instant::now() + Duration::from_secs(2));
    }

    /// Um clique num controle do queixo da TV — o mesmo em toda tela.
    pub fn apply_tv_control(&mut self, control: TvControl) {
        match control {
            TvControl::Power => self.toggle_tv_power(),
            // Com o menu de imagem aberto, VOL-/VOL+ ajustam o item, como
            // nas TVs de botão no painel.
            TvControl::VolUp => {
                if !self.menu_adjust(1) {
                    self.nudge_volume(1)
                }
            }
            TvControl::VolDown => {
                if !self.menu_adjust(-1) {
                    self.nudge_volume(-1)
                }
            }
            TvControl::Menu => {
                if self.tv_on() {
                    self.menu_press();
                }
            }
        }
    }

    /// O controle do queixo sob `(ox, oy)` (coordenadas de output), se houver.
    pub fn hit_tv_controls(&self, ox: i32, oy: i32) -> Option<TvControl> {
        let c = self.tv_power_buttons?;
        let inside = |r: Rect| r.contains_point((ox, oy));
        if inside(c.power) {
            Some(TvControl::Power)
        } else if inside(c.menu) {
            Some(TvControl::Menu)
        } else if inside(c.vol_up) {
            Some(TvControl::VolUp)
        } else if inside(c.vol_down) {
            Some(TvControl::VolDown)
        } else {
            None
        }
    }

    /// Restaura o volume (0..=16) sem acender o OSD — o app chama ao abrir.
    pub fn set_volume(&mut self, v: u8) {
        self.volume = v.min(16);
    }

    /// Restaura os ajustes de imagem do menu — o app chama ao abrir.
    /// Liga/desliga o filtro de vídeo composto (cabo AV) no quadro do jogo.
    pub fn set_composite(&mut self, on: bool) {
        self.composite = on;
    }

    pub fn set_picture(&mut self, p: Picture) {
        self.picture = p;
    }

    /// O ajuste de imagem atual (o app não usa; o quadro do jogo é filtrado
    /// no próprio upload).
    pub fn picture(&self) -> Picture {
        self.picture
    }

    /// MENU: abre no primeiro item, passa para o próximo, e depois do
    /// último fecha.
    fn menu_press(&mut self) {
        let next = match self.tv_menu {
            None => Some(0),
            Some((i, _)) if i + 1 < Picture::ITEMS => Some(i + 1),
            Some(_) => None,
        };
        self.tv_menu = next.map(|i| (i, Instant::now()));
    }

    /// VOL-/VOL+ com o menu aberto ajustam o item; `false` = menu fechado
    /// (o toque é volume mesmo).
    fn menu_adjust(&mut self, delta: i32) -> bool {
        let Some((item, _)) = self.menu_open() else {
            return false;
        };
        let v = self.picture.get(item) as i32 + delta * MENU_STEP as i32;
        self.picture.set(item, v.clamp(0, 100) as u8);
        self.tv_menu = Some((item, Instant::now()));
        true
    }

    /// O menu aberto (item e último toque); fecha sozinho parado.
    fn menu_open(&mut self) -> Option<(usize, Instant)> {
        if self.tv_menu.is_some_and(|(_, t)| t.elapsed() >= MENU_IDLE) {
            self.tv_menu = None;
        }
        self.tv_menu
    }

    /// Aplica o clique se ele caiu num controle do queixo; `true` se caiu.
    /// O queixo não tem outro botão, então chamar isto antes dos demais
    /// hit-tests de uma tela é seguro.
    pub fn try_tv_click(&mut self, ox: i32, oy: i32) -> bool {
        match self.hit_tv_controls(ox, oy) {
            Some(c) => {
                self.apply_tv_control(c);
                true
            }
            None => false,
        }
    }

    /// Um frame do tubo: avança as fases (Warming/Collapsing contam em
    /// frames; chamar uma vez por frame apresentado) e devolve o que ESTE
    /// frame desenha no vidro.
    fn tv_phase(&mut self) -> TvPhase {
        match self.tv_power {
            Some(TvPower::Warming { frames }) => {
                if frames + 1 >= TV_WARM_FRAMES {
                    self.tv_power = None; // ligada
                } else {
                    self.tv_power = Some(TvPower::Warming { frames: frames + 1 });
                }
            }
            Some(TvPower::Collapsing { frames }) => {
                if frames + 1 >= TV_COLLAPSE_FRAMES {
                    self.tv_power = Some(TvPower::Off);
                    // O hiss morre com a TV (o stream fecha junto).
                    self.hiss = None;
                } else {
                    self.tv_power = Some(TvPower::Collapsing { frames: frames + 1 });
                }
            }
            _ => {}
        }
        self.tv_phase_snapshot()
    }

    /// A fase do frame ATUAL, sem avançar o relógio.
    fn tv_phase_snapshot(&self) -> TvPhase {
        match self.tv_power {
            Some(TvPower::Warming { frames }) => TvPhase::WarmUp {
                t: frames as f32 / TV_WARM_FRAMES as f32,
            },
            Some(TvPower::Collapsing { frames }) => TvPhase::Collapse {
                t: frames as f32 / TV_COLLAPSE_FRAMES as f32,
            },
            Some(TvPower::Off) => TvPhase::Dead,
            None => TvPhase::On,
        }
    }

    /// O vidro morto (a textura pronta, refeita só quando o tamanho do tubo
    /// muda) deformado pela malha do tubo e com `alpha` (0..=255) — 255 cobre
    /// a imagem por inteiro, menos deixa o que está por baixo aparecer.
    fn draw_dead_glass(&mut self, mesh: &CrtMesh, alpha: u8) {
        let screen = self.screen;
        let size = (screen.width(), screen.height());
        if self.dead_glass.as_ref().is_none_or(|g| g.size != size) {
            self.dead_glass = self.build_dead_glass(size);
        }
        let Some(g) = &self.dead_glass else {
            return;
        };
        if alpha == 255 {
            let _ = self
                .canvas
                .render_geometry(&mesh.verts, Some(&g.tex), &mesh.indices[..]);
            return;
        }
        // O alfa vai nas cores dos vértices (a textura entra com blend).
        let a = alpha as f32 / 255.0;
        let mut verts = mesh.verts.clone();
        for v in &mut verts {
            v.color.a = a;
        }
        let _ = self
            .canvas
            .render_geometry(&verts, Some(&g.tex), &mesh.indices[..]);
    }

    /// Fotografa o que o tubo mostra agora (a região do vidro, já com a
    /// imagem desenhada) para esmagá-la no desligar.
    fn snapshot_screen(&mut self) {
        let screen = self.screen;
        // `read_pixels` fala em pixels físicos da janela inteira: a escala da
        // tela e o recuo do gabinete entram na conta.
        let k = self.canvas.scale().0.max(1.0);
        let px = |v: i32| (v as f32 * k).round() as i32;
        let shot = Rect::new(
            px(self.canvas_rect.x() + screen.x()),
            px(self.canvas_rect.y() + screen.y()),
            px(screen.width() as i32) as u32,
            px(screen.height() as i32) as u32,
        );
        let Ok(surf) = self.canvas.read_pixels(Some(shot)) else {
            return;
        };
        let Ok(surf) = surf.convert_format(SdlFormat::RGBA32) else {
            return;
        };
        let (w, h, pitch) = (surf.width(), surf.height(), surf.pitch() as usize);
        let Ok(mut tex) = self
            .canvas
            .create_texture_static(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
        else {
            return;
        };
        if surf
            .with_lock(|bytes| tex.update(None, bytes, pitch))
            .is_err()
        {
            return;
        }
        tex.set_blend_mode(BlendMode::None);
        tex.set_scale_mode(SdlScaleMode::Linear);
        self.collapse_snap = Some(tex);
    }

    /// O desligar de uma TV de tubo do fim dos anos 90: a imagem é
    /// ESMAGADA na vertical até virar uma linha clara, a linha encolhe até
    /// um ponto e o ponto brilha e some devagar (a persistência do fósforo).
    /// Nada de janela fechando: é a própria imagem que se comprime, com o
    /// brilho estourando à medida que ela afina.
    fn draw_collapse(&mut self, t: f32, mesh: &CrtMesh) {
        if self.collapse_snap.is_none() {
            self.snapshot_screen();
        }
        // O tubo apaga por baixo; o que sobra é só o que a fase desenha.
        self.draw_dead_glass(mesh, 255);
        let screen = self.screen;
        let (sw, sh) = (screen.width() as f32, screen.height() as f32);
        let (cx, cy) = (
            screen.x() + screen.width() as i32 / 2,
            screen.y() + screen.height() as i32 / 2,
        );
        const SQUASH_END: f32 = 0.5; // até aqui: imagem -> linha
        const LINE_END: f32 = 0.82; // até aqui: linha -> ponto; depois, o brilho do ponto
                                    // Fatores de escala da imagem (vertical, horizontal).
        let (fy, fx) = if t < SQUASH_END {
            ((1.0 - t / SQUASH_END).powf(2.4).max(0.012), 1.0)
        } else if t < LINE_END {
            (
                0.012,
                (1.0 - ((t - SQUASH_END) / (LINE_END - SQUASH_END)).powf(1.4)).max(0.0),
            )
        } else {
            (0.0, 0.0)
        };
        if fx > 0.0 {
            let (w, h) = ((sw * fx).max(2.0), (sh * fy).max(2.0));
            let dst = Rect::new(
                cx - (w / 2.0) as i32,
                cy - (h / 2.0) as i32,
                w as u32,
                h as u32,
            );
            if let Some(snap) = self.collapse_snap.as_mut() {
                // A imagem comprimida; quanto mais fina, mais estourada.
                snap.set_blend_mode(BlendMode::None);
                snap.set_alpha_mod(255);
                let _ = self.canvas.copy(snap, None, dst);
                // Só estoura quando já está fina (abaixo de ~1/4 da altura):
                // a imagem grossa ainda aparece com as cores.
                let boost = (1.0 - fy / 0.25).clamp(0.0, 1.0);
                if boost > 0.0 {
                    snap.set_blend_mode(BlendMode::Add);
                    for pass in 0..2 {
                        snap.set_alpha_mod((boost * 190.0 * (1.0 - pass as f32 * 0.4)) as u8);
                        let _ = self.canvas.copy(snap, None, dst);
                    }
                }
            }
            // A linha clara que a imagem vira: núcleo branco e halo azulado.
            let line_a = ((1.0 - fy / 0.25).clamp(0.0, 1.0) * 255.0) as u8;
            self.canvas.set_blend_mode(BlendMode::Add);
            for (grow, a) in [(5, line_a / 5), (3, line_a / 3), (1, line_a)] {
                self.canvas.set_draw_color(Color::RGBA(190, 205, 255, a));
                let _ = self.canvas.fill_rect(Rect::new(
                    dst.x(),
                    dst.y() - grow,
                    dst.width(),
                    dst.height() + (grow * 2) as u32,
                ));
            }
            self.canvas.set_blend_mode(BlendMode::Blend);
        } else {
            // O ponto: brilho quente que apaga sem pressa.
            let k = ((t - LINE_END) / (1.0 - LINE_END)).clamp(0.0, 1.0);
            let glow = (1.0 - k).powf(1.6);
            self.canvas.set_blend_mode(BlendMode::Add);
            for r in (2..=14).rev() {
                let a = (glow * (14 - r) as f32 / 14.0 * 90.0) as u8;
                disco_alpha(
                    &mut self.canvas,
                    cx,
                    cy,
                    (r as f32 * 1.8) as i32,
                    (255, 240, 205, a),
                );
            }
            disco_alpha(
                &mut self.canvas,
                cx,
                cy,
                3,
                (255, 255, 250, (glow * 255.0) as u8),
            );
            self.canvas.set_blend_mode(BlendMode::Blend);
        }
    }

    /// O ligar: um instante de tubo escuro (o filamento esquentando) e a
    /// imagem sobe do preto ganhando brilho — sem janela abrindo. O vidro
    /// morto vai ficando transparente com uma curva que arranca devagar.
    fn draw_warmup(&mut self, t: f32, mesh: &CrtMesh) {
        const DELAY: f32 = 0.14;
        if t < DELAY {
            self.draw_dead_glass(mesh, 255);
            return;
        }
        let p = ((t - DELAY) / (1.0 - DELAY)).clamp(0.0, 1.0);
        let alpha = ((1.0 - p.powf(1.8)) * 255.0) as u8;
        self.draw_dead_glass(mesh, alpha);
    }

    /// O vidro da fase por cima da imagem do tubo (a malha curva as bordas).
    fn draw_tv_phase_glass(&mut self, phase: &TvPhase, mesh: &CrtMesh) {
        if self.screen.width() == 0 || self.screen.height() == 0 {
            return;
        }
        if !matches!(phase, TvPhase::Collapse { .. }) {
            self.collapse_snap = None;
        }
        match *phase {
            TvPhase::On => {}
            TvPhase::Dead => self.draw_dead_glass(mesh, 255),
            TvPhase::Collapse { t } => self.draw_collapse(t, mesh),
            TvPhase::WarmUp { t } => self.draw_warmup(t, mesh),
        }
    }

    /// Sobe o vidro morto (`dead_glass_rgba`) numa textura estática.
    fn build_dead_glass(&mut self, size: (u32, u32)) -> Option<DeadGlass> {
        let (w, h) = size;
        let mut tex = self
            .canvas
            .create_texture_static(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
            .ok()?;
        tex.set_blend_mode(BlendMode::Blend);
        tex.set_scale_mode(SdlScaleMode::Nearest);
        tex.update(None, &dead_glass_rgba(w, h), (w * 4) as usize)
            .ok()?;
        Some(DeadGlass { size, tex })
    }

    /// O vidro da fase, entre a imagem do tubo e o bezel (que desenha por
    /// cima, curvando as bordas): TV desligada = vidro morto onde estaria a
    /// imagem do jogo — o jogo segue rodando. Avança a fase uma vez por
    /// quadro apresentado.
    pub(super) fn draw_tv_glass_before_bezel(&mut self, mesh: &CrtMesh) {
        let phase = self.tv_phase();
        self.draw_tv_phase_glass(&phase, mesh);
        draw_glass_sheen(&mut self.canvas, self.screen);
    }

    /// O retângulo (coordenadas de canvas) do botão focado, se foi
    /// desenhado no último quadro.
    fn pad_focus_rect(&self, f: PadFocus) -> Option<Rect> {
        match f {
            PadFocus::Panel(b) => self
                .panel_buttons
                .iter()
                .find(|(p, _)| *p == b)
                .map(|(_, r)| *r),
            PadFocus::Tv(t) => self.tv_power_buttons.map(|c| match t {
                TvControl::Power => c.power,
                TvControl::VolUp => c.vol_up,
                TvControl::VolDown => c.vol_down,
                TvControl::Menu => c.menu,
            }),
            PadFocus::Arrow(UpdateArrow::App) => self.update_arrows.0,
            PadFocus::Arrow(UpdateArrow::Core) => self.update_arrows.1,
        }
    }

    /// Desenha o anel do foco do controle (renovado a cada quadro pela tela
    /// dona; some em poucos quadros sem renovar).
    fn draw_pad_focus(&mut self) {
        let Some((f, ttl)) = self.pad_focus else {
            return;
        };
        self.pad_focus = (ttl > 1).then_some((f, ttl - 1));
        if let Some(r) = self.pad_focus_rect(f) {
            draw_focus_ring(&mut self.canvas, r);
        }
    }

    /// O lado TV de toda cena, logo antes do `present`: o que a TV escreve
    /// no vidro, o queixo com os controles (rects registrados a cada frame
    /// para o hit-test), os botões da janela e o anel de foco.
    pub(super) fn draw_tv_overlay(&mut self) {
        let prev = self.canvas.viewport();
        self.canvas.set_viewport(Some(self.canvas_rect));
        if !self.images.contains_key(&BRAND_LOGO_ID) {
            self.set_soft_image(BRAND_LOGO_ID, BRAND_LOGO_W, BRAND_LOGO_H, BRAND_LOGO_RGBA);
        }
        let on = self.tv_on();
        if !on {
            // O que a TV escreve morre com ela.
            self.tv_menu = None;
            self.volume_osd_until = None;
        }
        if self.volume_osd_until.is_some_and(|t| Instant::now() >= t) {
            self.volume_osd_until = None;
        }
        let menu = self.menu_open();
        let (picture, volume) = (self.picture, self.volume);
        let show_volume = self.volume_osd_until.is_some();
        let lines = self.chin_lines();
        let screen = self.screen;
        let k = screen.width() as f32 / GLASS_W;
        let band_h = screen.top() as f32 / k;
        let h = (self.canvas_rect.height() as i32 - screen.bottom()) as f32 / k;
        let perf = (self.perf_overlay && self.src.is_some())
            .then(|| perf_line(self.perf_fps, self.perf_cpu, self.perf_ram_mb));

        let mut glass = self.glass_pen();
        if show_volume && menu.is_none() {
            draw_volume_osd(&mut glass, volume);
        }
        if let Some((item, _)) = menu {
            draw_picture_menu(&mut glass, picture, item);
        }
        if let Some(line) = perf {
            draw_perf_overlay(&mut glass, band_h, &line);
        }
        let glass_h = screen.height() as f32 / k;
        let side = screen.left() as f32 / k;
        let controls = draw_chin(&mut glass.sub(0.0, glass_h, 1.0), side, h, on, &lines);
        self.tv_power_buttons = Some(controls);
        self.window_buttons = draw_window_buttons(&mut self.canvas, self.fullscreen);
        self.draw_pad_focus();
        self.canvas.set_viewport(Some(prev));
    }

    /// O lápis nas medidas do vidro (846 de largura), chapado por cima dele.
    pub(super) fn glass_pen(&mut self) -> Pen<'_> {
        let s = self.screen;
        Pen::new(
            &mut self.canvas,
            &mut self.font,
            &self.images,
            (s.x() as f32, s.y() as f32),
            s.width() as f32 / GLASS_W,
        )
    }
}

/// A malha do brilho do vidro, pronta: depende só do retângulo do tubo e
/// da curvatura (`crt_warp()`) — as cores são constantes, nada por quadro.
struct SheenMesh {
    /// (x, y, w, h do tubo, bits do warp): mudou qualquer um, refaz.
    key: (i32, i32, u32, u32, u32),
    verts: Vec<Vertex>,
    idx: Vec<i32>,
}

thread_local! {
    /// O cache da malha do brilho. `draw_glass` é função livre (as capturas
    /// não têm `&mut self`), então o cache mora aqui; tudo roda na thread
    /// de UI (o canvas do SDL não sai dela).
    static SHEEN: std::cell::RefCell<Option<SheenMesh>> =
        const { std::cell::RefCell::new(None) };
}

/// A chave do cache do brilho: a posição entra porque os vértices são
/// absolutos no canvas; o warp entra em bits (o ajuste da curvatura muda
/// a geometria sem mexer no tamanho).
fn sheen_key(screen: Rect, warp: f32) -> (i32, i32, u32, u32, u32) {
    (
        screen.x(),
        screen.y(),
        screen.width(),
        screen.height(),
        warp.to_bits(),
    )
}

/// O brilho do vidro, sempre presente (a TV ligada ou não): uma mancha
/// de luz difusa no alto à esquerda, uma faixa diagonal mais fina e um
/// aro claro rente à borda — tudo sobre a mesma grade curva da imagem,
/// para o vidro parecer abaulado e não um adesivo plano. A malha (625
/// vértices com exp/powi) fica em cache e só é refeita quando o tubo ou o
/// warp mudam — antes eram ~35 KB alocados e recalculados todo quadro.
fn draw_glass_sheen(canvas: &mut WindowCanvas, screen: Rect) {
    let warp = CRT_WARP;
    let key = sheen_key(screen, warp);
    SHEEN.with_borrow_mut(|cache| {
        if !cache.as_ref().is_some_and(|m| m.key == key) {
            *cache = Some(build_glass_sheen(screen, warp, key));
        }
        let m = cache.as_ref().unwrap();
        canvas.set_blend_mode(BlendMode::Blend);
        let _ = canvas.render_geometry(&m.verts, None::<&Texture>, &m.idx[..]);
    });
}

fn build_glass_sheen(screen: Rect, warp: f32, key: (i32, i32, u32, u32, u32)) -> SheenMesh {
    const N: usize = 24;
    let (sx, sy) = (screen.x() as f32, screen.y() as f32);
    let (sw, sh) = (screen.width() as f32, screen.height() as f32);
    let z = sdl3::render::FPoint::new(0.0, 0.0);
    let mut verts = Vec::with_capacity((N + 1) * (N + 1));
    for j in 0..=N {
        for i in 0..=N {
            let (u, v) = (i as f32 / N as f32, j as f32 / N as f32);
            let (cx, cy) = (u * 2.0 - 1.0, v * 2.0 - 1.0);
            let dx = cx * (1.0 - warp * cy * cy);
            let dy = cy * (1.0 - warp * cx * cx);
            // Mancha: gaussiana larga centrada em (0,22; 0,20).
            let (mx, my) = ((u - 0.22) / 0.30, (v - 0.20) / 0.26);
            let blob = (-(mx * mx + my * my)).exp() * 0.10;
            // Faixa diagonal: some ao se afastar da reta u + v = 0,62.
            let d = (u + v - 0.62) / 0.07;
            let streak = (-(d * d)).exp() * 0.02 * (1.0 - v).clamp(0.0, 1.0);
            // Aro: luz que pega na borda do vidro curvo.
            let edge = cx.abs().max(cy.abs());
            let rim = ((edge - 0.90) / 0.10).clamp(0.0, 1.0).powi(2) * 0.05;
            let a = (blob + streak + rim).min(0.20);
            verts.push(Vertex {
                position: sdl3::render::FPoint::new(
                    sx + (dx * 0.5 + 0.5) * sw,
                    sy + (dy * 0.5 + 0.5) * sh,
                ),
                color: FColor::RGBA(0.96, 0.98, 1.0, a),
                tex_coord: z,
            });
        }
    }
    let stride = (N + 1) as i32;
    let mut idx = Vec::with_capacity(N * N * 6);
    for j in 0..N as i32 {
        for i in 0..N as i32 {
            let a = j * stride + i;
            idx.extend_from_slice(&[a, a + stride, a + 1, a + 1, a + stride, a + stride + 1]);
        }
    }
    SheenMesh { key, verts, idx }
}
