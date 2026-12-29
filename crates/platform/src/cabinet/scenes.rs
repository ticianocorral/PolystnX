//! Gabinete: scenes (extraído de `cabinet/mod.rs`, sem mudança de comportamento).

use super::kit::{Pen, FLAT_H, FLAT_W};
use super::modal::draw_cards;
use super::*;

/// O sinal na entrada da TV neste quadro.
#[derive(Clone, Copy)]
pub(super) enum Signal {
    /// Nada: a tela do app cobre o vidro.
    None,
    /// Entrada sem sinal: o azul de AV, com este brilho (0..=1).
    Static(f32),
    /// O último quadro do jogo, nesta proporção.
    Game(f32),
}

/// Que painel acompanha a TV.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Side {
    /// O do jogo carregado — ou o da tela inicial, sem nenhum.
    Game,
    Shelf,
    Settings,
}

impl Cabinet {
    /// Present of every frame, through the trace watchdog (`PSX_XPERIENCE_TRACE=
    /// 1`): present is where a GPU/compositor/display stall shows up — telling
    /// it apart from a slow app loop is the whole point of the trace.
    /// O `present` das cenas com tubo: o lado TV (vidro da fase, OSD de
    /// volume e controles do queixo) entra por cima de tudo, uma vez só.
    pub(super) fn present_tube(&mut self) {
        self.draw_tv_overlay();
        self.feed_tube_sound();
        self.present_and_time();
    }

    pub(super) fn present_and_time(&mut self) {
        let _span = crate::TraceSpan::new("present");
        // DEBUG-CI: dump do composto em frames marcados (diagnóstico headless).
        if let Some(path) = debug_composite_path() {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            if n == 60 || n == 240 || n == 600 || n == 1200 {
                let named = format!("{path}.{n}.bmp");
                let _ = self
                    .canvas
                    .read_pixels(None::<Rect>)
                    .and_then(|s| s.save_bmp(std::path::Path::new(&named)));
                log::info!("debug composite: frame {n} -> {named}");
            }
        }
        self.canvas.present();
    }

    /// Algo se mexe sozinho no gabinete (disco girando ou parando, aviso com
    /// prazo no OSD, canal na tela): quem pace pelo ritmo ocioso segura os
    /// 60 Hz. Conservador — na dúvida, `true`.
    pub fn animating(&self) -> bool {
        self.spin_speed > 0.0
            || !self.osd_queue.is_empty()
            || self.ch3_until.is_some()
            || self.tv_transitioning()
            || self.volume_osd_until.is_some()
            || self.tv_menu.is_some()
    }

    /// Mede a cena para o tamanho atual da janela: o gabinete, o vidro e a
    /// moldura. Devolve a coluna do painel.
    pub(super) fn layout(&mut self) -> Rect {
        let (real_w, real_h) = self.out_size_or((1280, 720));
        self.canvas_rect = cabinet_canvas_rect(real_w, real_h);
        let (out_w, out_h) = (self.canvas_rect.width(), self.canvas_rect.height());
        let panel = panel_rect(out_w, out_h);
        let cab_w = out_w.saturating_sub(panel.width());
        self.screen = tube_area(cab_w, out_h);
        self.ensure_bezel(cab_w, out_h, self.screen);
        panel
    }

    /// Desenha a janela inteira no alvo atual, SEM apresentar: o sinal no
    /// vidro, o que a tela do app pôs por cima dele (`glass` = a opacidade
    /// do buffer do vidro), a moldura e o painel ao lado.
    pub(super) fn draw_scene(&mut self, signal: Signal, glass: Option<f32>, side: Side) {
        if side == Side::Game {
            // Console fora do ar: a cena trocou, o motor não — a inércia do
            // disco segue em qualquer cena que mostra o console.
            let spinning = self
                .panel
                .as_ref()
                .is_some_and(|p| p.has_cartridge && p.powered && !p.lid_open);
            self.tick_spin(spinning);
        }
        let panel = self.layout();
        // O som ambiente segue o sinal: chiado só na TV sem imagem.
        match signal {
            Signal::Static(level) if self.static_hiss => self.queue_static_hiss(level),
            Signal::None => {}
            _ => {
                if let Some(h) = &self.hiss {
                    h.clear();
                }
            }
        }
        if !matches!(signal, Signal::Game(_)) {
            self.reap_idle_audio();
        }
        if self.ch3_until.is_some_and(|until| Instant::now() >= until) {
            self.ch3_until = None;
        }

        self.canvas
            .set_draw_color(Color::RGB(RECESS.0, RECESS.1, RECESS.2));
        self.canvas.clear();
        self.canvas.set_viewport(Some(self.canvas_rect));
        let full = self.mesh_2d();
        match signal {
            Signal::None => {}
            Signal::Static(level) => {
                self.update_noise_tex(level);
                if let Some(nt) = &self.noise_tex {
                    let _ =
                        self.canvas
                            .render_geometry(&full.verts, Some(&nt.tex), &full.indices[..]);
                }
                // Sem sinal o "AV 1" fica o tempo todo, como numa TV parada
                // na entrada composta.
                chrome::draw_av_osd(&mut self.glass_pen());
            }
            Signal::Game(aspect) => {
                self.tube.aspect = resolve_aspect(aspect);
                self.ensure_mesh(fit_aspect_in(self.screen, self.tube.aspect));
                if let (Some(src), Some(mesh)) = (&self.src, &self.mesh) {
                    let _ =
                        self.canvas
                            .render_geometry(&mesh.verts, Some(&src.tex), &mesh.indices[..]);
                }
                if self.ch3_until.is_some() {
                    chrome::draw_av_osd(&mut self.glass_pen());
                }
            }
        }
        if let (Some(alpha), Some(st)) = (glass, &self.screen_tex) {
            if alpha >= 1.0 {
                let _ = self
                    .canvas
                    .render_geometry(&full.verts, Some(&st.tex), &full.indices[..]);
            } else if alpha > 0.0 {
                let mesh = build_crt_mesh(self.screen, alpha);
                let _ = self
                    .canvas
                    .render_geometry(&mesh.verts, Some(&st.tex), &mesh.indices[..]);
            }
        }
        self.draw_burn();
        self.draw_tv_glass_before_bezel(&full);
        self.mesh_2d = Some(full);
        if let Some(b) = &self.bezel {
            let _ = self.canvas.render_geometry(&b.verts, None, &b.indices[..]);
        }
        self.draw_side(side, panel);
        self.canvas.set_viewport(None);
    }

    /// O painel ao lado da TV, com os cliques dele registrados.
    fn draw_side(&mut self, side: Side, rect: Rect) {
        self.update_arrows = (None, None);
        let (canvas, font, images) = (&mut self.canvas, &mut self.font, &self.images);
        match side {
            Side::Game => {
                let view = PanelView {
                    spin: self.spin,
                    session: self.session,
                    core_prompt: self.idle_core_prompt.as_deref(),
                    dev_mode: self.dev_mode,
                    core_status: self.core_status.as_deref(),
                    nameplate: &self.nameplate,
                    updates: self.nameplate_updates,
                };
                (self.panel_buttons, self.update_arrows) =
                    draw_panel(canvas, font, images, self.panel.as_ref(), rect, &view);
            }
            Side::Shelf => {
                self.shelf_buttons =
                    draw_shelf_panel(canvas, font, images, self.shelf_panel.as_ref(), rect);
            }
            Side::Settings => {
                self.settings_buttons =
                    draw_settings_panel(canvas, font, images, self.settings_panel.as_ref(), rect);
            }
        }
    }

    /// O sinal que fica atrás do caderno e dos diálogos: o quadro parado do
    /// jogo com o console ligado, a tela sem sinal com ele desligado.
    fn backdrop(&self, wanted: ModalBackdrop) -> Signal {
        match wanted {
            ModalBackdrop::Static(level) => Signal::Static(level),
            ModalBackdrop::Frame { aspect_ratio } if self.src.is_some() => {
                Signal::Game(aspect_ratio)
            }
            ModalBackdrop::Frame { .. } => Signal::Static(0.0),
        }
    }

    /// Desenha por cima do vidro pronto, sem a curva do tubo, na área de
    /// [`FLAT_W`]×[`FLAT_H`] que cabe nele. Os cliques saem em pixels do
    /// gabinete.
    fn draw_flat<R>(&mut self, draw: impl FnOnce(&mut Pen) -> R) -> R {
        let g = self.screen;
        let (gw, gh) = (g.width() as f32, g.height() as f32);
        let k = (gw / FLAT_W).min(gh / FLAT_H);
        let x = g.x() as f32 + (gw - FLAT_W * k) / 2.0;
        let y = g.y() as f32 + (gh - FLAT_H * k) / 2.0;
        // `draw_scene` devolve o viewport da janela inteira; numa ultrawide o
        // gabinete fica centrado entre faixas, e é nele que o vidro mede (e
        // que os cliques chegam, ver `window_to_output`).
        let prev = self.canvas.viewport();
        self.canvas.set_viewport(Some(self.canvas_rect));
        let (canvas, font, images) = (&mut self.canvas, &mut self.font, &self.images);
        let out = draw(&mut Pen::new(canvas, font, images, (x, y), k));
        self.canvas.set_viewport(Some(prev));
        out
    }

    /// O diálogo aberto sobre o jogo escurecido; o resto da interface não
    /// muda. A tela dos memory cards enche o vidro e segue a curva dele; os
    /// cartões são chapados.
    fn modal_scene(&mut self, backdrop: ModalBackdrop) {
        let signal = self.backdrop(backdrop);
        let modal = self.modal.take();
        self.modal_buttons.clear();
        self.modal_curved = false;
        let cards = modal.as_ref().filter(|m| m.draft.is_none());
        if let Some(cards) = cards.and_then(|m| m.cards.as_ref()) {
            let mut buttons = Vec::new();
            let draw = |d: &mut Screen| buttons = draw_cards(&mut d.pen(GLASS_W), cards);
            self.paint_glass((0, 0, 0, 178), draw);
            self.draw_scene(signal, Some(1.0), Side::Game);
            self.modal_buttons = buttons;
            self.modal_curved = true;
        } else {
            self.paint_glass((0, 0, 0, 178), |_| {});
            self.draw_scene(signal, Some(1.0), Side::Game);
            if let Some(modal) = &modal {
                self.modal_buttons = self.draw_flat(|p| draw_modal(p, modal));
            }
            self.draw_osk();
        }
        self.modal = modal;
    }

    pub fn present_modal(&mut self, backdrop: ModalBackdrop) {
        self.modal_scene(backdrop);
        self.present_tube();
    }

    /// [`Cabinet::present_modal`] num BMP, sobre o último quadro.
    pub fn capture_modal_bmp(&mut self, path: &std::path::Path) -> Result<(), PlatformError> {
        self.capture(path, |c| {
            c.modal_scene(ModalBackdrop::Frame {
                aspect_ratio: 4.0 / 3.0,
            })
        })
    }

    fn pause_scene(&mut self) {
        let signal = self.backdrop(ModalBackdrop::Frame {
            aspect_ratio: 4.0 / 3.0,
        });
        self.paint_glass((0, 0, 0, 178), |_| {});
        self.draw_scene(signal, Some(1.0), Side::Game);
        let pause = self.pause.take();
        self.pause_buttons = match &pause {
            Some(pause) => self.draw_flat(|p| draw_pause_book(p, pause)),
            None => Vec::new(),
        };
        self.pause = pause;
        self.draw_osk();
    }

    /// Mostra o teclado na tela sobre o diálogo ou o caderno em edição, com
    /// o texto e o título do campo; `None` o tira.
    pub fn set_osk(&mut self, osk: Option<(&Osk, &TextField, &str)>) {
        self.osk = osk.map(|(o, f, title)| (o.clone(), f.clone(), title.to_string()));
    }

    fn draw_osk(&mut self) {
        if let Some((osk, field, title)) = self.osk.take() {
            self.draw_flat(|p| osk.draw(p, (FLAT_W, FLAT_H), &field, &title));
            self.osk = Some((osk, field, title));
        }
    }

    /// O caderno aberto dentro da TV, com o console e o painel no lugar.
    pub fn present_pause(&mut self) {
        self.pause_scene();
        self.present_tube();
    }

    /// [`Cabinet::present_pause`] num BMP.
    pub fn capture_pause_bmp(&mut self, path: &std::path::Path) -> Result<(), PlatformError> {
        self.capture(path, |c| c.pause_scene())
    }

    /// Só para os exemplos de foto: o tamanho em pixels das capturas, quando
    /// não é o da janela (uma janela mais alta que a tela é cortada pelo
    /// sistema; o dobro da largura dela fotografa como numa tela Retina).
    #[doc(hidden)]
    pub fn set_capture_size(&mut self, size: Option<(u32, u32)>) {
        self.capture_size = size;
    }

    /// Roda `render` com a janela trocada por uma textura do tamanho lógico
    /// dela e salva o resultado num BMP: a mesma cena que iria para a tela,
    /// sem depender de a janela estar visível.
    pub(super) fn capture(
        &mut self,
        path: &std::path::Path,
        render: impl FnOnce(&mut Self),
    ) -> Result<(), PlatformError> {
        let sdl = |e: sdl3::Error| PlatformError::Sdl(e.to_string());
        let (w, h) = match self.capture_size {
            Some(size) => size,
            None => self.out_size_or((1280, 720)),
        };
        let target = self
            .canvas
            .create_texture_target(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
            .map_err(|e| PlatformError::Sdl(e.to_string()))?;
        let set_target = |c: &WindowCanvas, tex: *mut sdl3::sys::render::SDL_Texture| {
            // SAFETY: o renderer é o da janela, vivo enquanto `self` vive, e
            // `target` só é destruída depois de o alvo voltar à janela.
            unsafe { sdl3::sys::render::SDL_SetRenderTarget(c.raw(), tex) }
        };
        if !set_target(&self.canvas, target.raw()) {
            return Err(sdl(sdl3::get_error()));
        }
        render(self);
        self.draw_tv_overlay();
        let saved = self
            .canvas
            .read_pixels(None::<Rect>)
            .and_then(|s| s.save_bmp(path))
            .map_err(sdl);
        set_target(&self.canvas, std::ptr::null_mut());
        // A cena seguinte refaz a escala e os buffers para a janela.
        self.out_size_or((1280, 720));
        saved
    }

    /// Whether image `id` is already decoded and cached — e.g. to decide
    /// whether any cover art exists at all before choosing how to lay out
    /// the shelf (grid vs. list, plan §3.1). Same lookup `Screen::has_image`
    /// does from inside a `frame_2d` closure, exposed here for callers that
    /// need the answer *before* they can build that closure.
    pub fn has_image(&self, id: u64) -> bool {
        self.images.contains_key(&id)
    }

    /// O tamanho do vidro da TV em pontos — o espaço em que toda tela
    /// desenha e recebe clique, o mesmo em todas elas.
    pub fn glass_size(&self) -> (u32, u32) {
        let (real_w, real_h) = match self.capture_size {
            Some((w, h)) => {
                let k = (w as f32 / self.canvas.window().size().0.max(1) as f32).max(1.0);
                ((w as f32 / k).round() as u32, (h as f32 / k).round() as u32)
            }
            None => logical_output(&self.canvas).unwrap_or((1280, 720)),
        };
        let rect = cabinet_canvas_rect(real_w, real_h);
        let (out_w, out_h) = (rect.width(), rect.height());
        let s = tube_area(
            out_w.saturating_sub(panel_rect(out_w, out_h).width()),
            out_h,
        );
        (s.width(), s.height())
    }

    // --- game path -------------------------------------------------------

    /// Draw one frame to the window. `aspect_ratio <= 0` means "use 4:3".
    pub fn present_frame(&mut self, frame: &FrameRef, aspect_ratio: f32) {
        self.render_frame_scene(frame, aspect_ratio);
        self.present_tube();
    }

    /// O jogo rodando: sobe o quadro e desenha a janela, sem apresentar.
    pub(super) fn render_frame_scene(&mut self, frame: &FrameRef, aspect_ratio: f32) {
        self.ensure_src(frame.width, frame.height, frame.format);
        self.upload(frame);
        self.tube.sample_frame(frame);
        self.draw_scene(Signal::Game(aspect_ratio), None, Side::Game);
    }

    /// Um passo da RAMPA do motor do leitor — o disco gira a 420 °/s com o
    /// console ligado, disco assentado e tampa fechada; sem qualquer um
    /// desses, o alvo é 0 e o giro COASTA (aceleração na arrancada, freio
    /// na parada, °/s²: ~1.5 s até o giro cheio, ~2 s até parar), SEMPRE
    /// parando no ângulo em que está. Por relógio: FMV pesada atrasa o
    /// QUADRO, não a velocidade do disco. Chamado por toda cena que
    /// desenha o painel — o desligar troca a cena (`render_frame_scene` →
    /// `render_static_scene`), e sem o tick lá o disco congelava seco no
    /// clique do Power em vez de frear com inércia.
    pub(super) fn tick_spin(&mut self, spinning: bool) {
        let now = Instant::now();
        let dt = self
            .spin_last
            .replace(now)
            .map_or(0.0, |t| (now - t).as_secs_f32())
            .min(0.1);
        let target = if spinning { 420.0 } else { 0.0 };
        if self.spin_speed != target {
            let rate = if target > self.spin_speed {
                280.0
            } else {
                210.0
            };
            self.spin_speed = if target > self.spin_speed {
                (self.spin_speed + rate * dt).min(target)
            } else {
                (self.spin_speed - rate * dt).max(target)
            };
        }
        if self.spin_speed > 0.0 {
            self.spin = (self.spin + self.spin_speed * dt) % 360.0;
        }
    }

    /// [`Cabinet::present_frame`] num BMP: a janela como ela sai, moldura,
    /// curva e painel, mesmo sem janela visível.
    pub fn capture_bmp(
        &mut self,
        frame: &FrameRef,
        aspect_ratio: f32,
        path: &std::path::Path,
    ) -> Result<(), PlatformError> {
        self.capture(path, |c| c.render_frame_scene(frame, aspect_ratio))
    }

    pub(super) fn upload(&mut self, frame: &FrameRef) {
        let expected_pitch = frame.width as usize * frame.format.bytes_per_pixel();
        let pitch = if frame.pitch == 0 {
            expected_pitch
        } else {
            frame.pitch
        };
        let picture = self.picture;
        let mut buf = std::mem::take(&mut self.picture_buf);
        let mut tmp = std::mem::take(&mut self.picture_tmp);
        let Some(src) = self.src.as_mut() else {
            return;
        };
        // Ajustes de imagem do menu da TV: só com algo fora do neutro e no
        // formato que o filtro entende; no padrão o quadro vai direto.
        let filtered =
            frame.format == PixelFormat::Xrgb8888 && (!picture.is_neutral() || self.composite);
        let r = if filtered {
            let (w, h) = (frame.width as usize, frame.height as usize);
            picture::apply(frame.pixels, w, h, pitch, picture, &mut buf, &mut tmp);
            if self.composite {
                composite::apply(&mut buf, w, h);
            }
            src.tex.update(None, &buf, frame.width as usize * 4)
        } else {
            src.tex.update(None, frame.pixels, pitch)
        };
        self.picture_buf = buf;
        self.picture_tmp = tmp;
        // Perda do dispositivo de vídeo não derruba o app: o quadro é pulado.
        if let Err(e) = r {
            log::warn!("upload do quadro falhou ({e}) — quadro pulado");
        }
    }

    pub(super) fn ensure_src(&mut self, w: u32, h: u32, format: PixelFormat) {
        let stale = match &self.src {
            Some(s) => s.w != w || s.h != h || s.format != format,
            None => true,
        };
        if stale {
            log::debug!(
                "ensure_src: criando {}x{} {:?} (era {:?})",
                w,
                h,
                format,
                self.src.as_ref().map(|s| (s.w, s.h, s.format))
            );
            let mut tex = self
                .canvas
                .create_texture_streaming(format.sdl(), w, h)
                .map(Tex::new)
                .expect("create streaming texture");
            tex.set_scale_mode(SdlScaleMode::Linear);
            self.src = Some(SrcTexture { tex, w, h, format });
        }
    }

    /// O mesh do caminho 2D em cache (a tela inteira, sem warp de aspecto):
    /// `mesh_2d` quando o tamanho confere, `None` para reconstruir.
    pub(super) fn mesh_2d(&mut self) -> CrtMesh {
        match &self.mesh_2d {
            Some(m) if m.dst == self.screen => {}
            _ => self.mesh_2d = Some(build_crt_mesh(self.screen, 1.0)),
        }
        self.mesh_2d.take().unwrap()
    }

    pub(super) fn ensure_mesh(&mut self, dst: Rect) {
        if matches!(&self.mesh, Some(m) if m.dst == dst) {
            return;
        }
        self.mesh = Some(build_crt_mesh(dst, 1.0));
    }

    pub(super) fn ensure_bezel(&mut self, out_w: u32, out_h: u32, screen: Rect) {
        let key = (out_w, out_h, screen);
        if matches!(&self.bezel, Some(b) if b.key == key) {
            return;
        }
        self.bezel = Some(build_bezel_mesh(out_w, out_h, screen, key));
    }

    // --- 2D path (selector) --------------------------------------------
    //
    // The selector draws flat 2D into an offscreen buffer the size of the tube
    // opening, which is then composited through the CRT mesh just like a game
    // frame — so the shelf bulges with the same tube.

    /// Atualiza uma imagem "viva" — redesenhada a cada quadro por quem a
    /// registra (a tela de baixa resolução do Cheater Fish): reaproveita a
    /// textura enquanto o tamanho não muda e amplia SEM filtro, para os
    /// pixels grossos ficarem nítidos como num console de 32 bits.
    pub fn update_live_image(&mut self, id: u64, w: u32, h: u32, rgba: &[u8]) {
        if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
            return;
        }
        if let Some(img) = self.images.get_mut(&id) {
            if img.w == w && img.h == h {
                let _ = img.tex.update(None, rgba, (w * 4) as usize);
                return;
            }
        }
        let Ok(mut tex) = self
            .canvas
            .create_texture_static(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
        else {
            return;
        };
        if tex.update(None, rgba, (w * 4) as usize).is_err() {
            return;
        }
        tex.set_blend_mode(BlendMode::None);
        tex.set_scale_mode(SdlScaleMode::Nearest);
        self.images.insert(
            id,
            ImgTex {
                tex,
                w,
                h,
                content: (0, 0, w, h),
                vazado: false,
                mips: Vec::new(),
            },
        );
    }

    pub fn set_image(&mut self, id: u64, w: u32, h: u32, rgba: &[u8]) {
        if w == 0 || h == 0 || rgba.len() < (w * h * 4) as usize {
            return;
        }
        let vazado = rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 250);
        // Arte vazada (render 3D em ângulo): a matte do render —
        // anti-aliasing CINZA em volta da caixa — vira franja cinza quando a
        // textura é reduzida com filtro linear. No upload, limpa: semi cinza
        // sai do todo. Em seguida, SANGRIA DE BORDA: o rgb dos texels
        // vazados herda a cor do conteúdo vizinho — com filtro linear, o
        // contorno mistura caixa com caixa (e não com preto/cinza), e quem
        // faz o fade é só o alpha: transparência de verdade, sem halo
        // escuro na volta nem sombra na base.
        let rgba_limpa;
        let rgba = if vazado {
            let mut limpa = rgba.to_vec();
            for p in limpa.as_chunks_mut::<4>().0 {
                let (r, g, b, a) = (p[0], p[1], p[2], p[3]);
                if a > 0 && a < 250 && r.abs_diff(g) < 24 && g.abs_diff(b) < 24 {
                    p[3] = 0;
                }
            }
            let (wu, hu) = (w as usize, h as usize);
            for _ in 0..2 {
                let fonte = limpa.clone();
                for y in 0..hu {
                    for x in 0..wu {
                        let i = (y * wu + x) * 4;
                        if fonte[i + 3] != 0 {
                            continue;
                        }
                        let vizinho = [
                            x.checked_sub(1).map(|nx| (nx, y)),
                            Some((x + 1, y)).filter(|&(nx, _)| nx < wu),
                            y.checked_sub(1).map(|ny| (x, ny)),
                            Some((x, y + 1)).filter(|&(_, ny)| ny < hu),
                        ]
                        .into_iter()
                        .flatten()
                        .find(|&(nx, ny)| fonte[(ny * wu + nx) * 4 + 3] > 0);
                        if let Some((nx, ny)) = vizinho {
                            let j = (ny * wu + nx) * 4;
                            limpa[i] = fonte[j];
                            limpa[i + 1] = fonte[j + 1];
                            limpa[i + 2] = fonte[j + 2];
                        }
                    }
                }
            }
            rgba_limpa = limpa;
            &rgba_limpa
        } else {
            rgba
        };
        self.upload_image(id, (w, h), rgba, vazado);
    }

    /// Como [`Cabinet::set_image`], com os pixels exatamente como vieram: para
    /// brilhos e sombras, em que o cinza translúcido é o desenho.
    pub fn set_soft_image(&mut self, id: u64, w: u32, h: u32, rgba: &[u8]) {
        if w > 0 && h > 0 && rgba.len() >= (w * h * 4) as usize {
            self.upload_image(id, (w, h), rgba, true);
        }
    }

    fn upload_image(&mut self, id: u64, (w, h): (u32, u32), rgba: &[u8], vazado: bool) {
        let mut tex = match self
            .canvas
            .create_texture_static(SdlFormat::RGBA32, w, h)
            .map(Tex::new)
        {
            Ok(t) => t,
            Err(e) => {
                log::warn!("cabinet: texture {w}x{h}: {e}");
                return;
            }
        };
        if tex.update(None, rgba, (w * 4) as usize).is_err() {
            return;
        }
        tex.set_blend_mode(BlendMode::Blend);
        tex.set_scale_mode(SdlScaleMode::Linear);
        let mips = build_mips(&mut self.canvas, &mut tex, w, h);
        self.images.insert(
            id,
            ImgTex {
                tex,
                w,
                h,
                content: content_bbox(w, h, rgba),
                vazado,
                mips,
            },
        );
    }

    /// Solta uma imagem registrada.
    pub fn remove_image(&mut self, id: u64) {
        self.images.remove(&id);
    }

    /// A imagem `id` tem transparência de verdade (fundo vazado) — ver
    /// [`ImgTex::vazado`]. Imagem desconhecida: `false`.
    pub fn image_vazado(&self, id: u64) -> bool {
        self.images.get(&id).is_some_and(|img| img.vazado)
    }

    /// Uma tela dentro do vidro com o painel da tela inicial (ou do jogo) ao
    /// lado: `draw` pinta num buffer do tamanho do vidro
    /// ([`Cabinet::glass_size`]), que passa pela curva do tubo.
    pub fn frame_idle_2d<F: FnOnce(&mut Screen)>(&mut self, bg: (u8, u8, u8), draw: F) {
        self.glass_scene(bg, draw, Side::Game);
        self.present_tube();
    }

    /// Como [`Cabinet::frame_idle_2d`], com o painel da estante.
    pub fn frame_shelf<F: FnOnce(&mut Screen)>(&mut self, bg: (u8, u8, u8), draw: F) {
        self.glass_scene(bg, draw, Side::Shelf);
        self.present_tube();
    }

    /// Como [`Cabinet::frame_idle_2d`], com o painel das configurações.
    pub fn frame_settings<F: FnOnce(&mut Screen)>(&mut self, bg: (u8, u8, u8), draw: F) {
        self.glass_scene(bg, draw, Side::Settings);
        self.present_tube();
    }

    pub fn capture_idle_2d<F: FnOnce(&mut Screen)>(
        &mut self,
        bg: (u8, u8, u8),
        draw: F,
        path: &std::path::Path,
    ) -> Result<(), PlatformError> {
        self.capture(path, |c| c.glass_scene(bg, draw, Side::Game))
    }

    pub fn capture_shelf<F: FnOnce(&mut Screen)>(
        &mut self,
        bg: (u8, u8, u8),
        draw: F,
        path: &std::path::Path,
    ) -> Result<(), PlatformError> {
        self.capture(path, |c| c.glass_scene(bg, draw, Side::Shelf))
    }

    pub fn capture_settings<F: FnOnce(&mut Screen)>(
        &mut self,
        bg: (u8, u8, u8),
        draw: F,
        path: &std::path::Path,
    ) -> Result<(), PlatformError> {
        self.capture(path, |c| c.glass_scene(bg, draw, Side::Settings))
    }

    fn glass_scene<F: FnOnce(&mut Screen)>(&mut self, bg: (u8, u8, u8), draw: F, side: Side) {
        self.paint_glass((bg.0, bg.1, bg.2, 255), draw);
        self.draw_scene(Signal::None, Some(1.0), side);
    }

    /// Pinta `draw` no buffer do vidro, sobre `bg` (que pode ser
    /// translúcido: o sinal da TV aparece por baixo).
    pub(super) fn paint_glass<F: FnOnce(&mut Screen)>(&mut self, bg: (u8, u8, u8, u8), draw: F) {
        self.layout();
        let (sw, sh) = (self.screen.width(), self.screen.height());
        self.ensure_screen_tex(sw, sh);
        let Self {
            canvas,
            screen_tex,
            font,
            images,
            ..
        } = self;
        let Some(st) = screen_tex.as_mut() else {
            return;
        };
        let k = st.w as f32 / sw.max(1) as f32;
        let _ = canvas.with_texture_canvas(&mut st.tex, |c| {
            let _ = c.set_scale(k, k);
            c.set_blend_mode(BlendMode::Blend);
            c.set_draw_color(Color::RGBA(bg.0, bg.1, bg.2, bg.3));
            c.clear();
            draw(&mut Screen {
                canvas: c,
                font,
                images: &*images,
                w: sw,
                h: sh,
            });
            c.set_clip_rect(ClippingRect::None);
        });
        self.canvas.set_clip_rect(ClippingRect::None);
    }
}
