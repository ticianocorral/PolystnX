//! Os sinais de idade da TV: o alto-falante pequeno, o chiado agudo do
//! flyback, os estalos do vidro esquentando e a marca que a imagem parada
//! deixa no fósforo (burn-in).

use super::*;

/// A taxa do som do tubo: alta o bastante para o flyback de 15.734 Hz.
const RATE: u32 = 48_000;
/// O flyback do NTSC: a frequência horizontal.
const FLYBACK_HZ: f32 = 15_734.0;
/// A grade do burn-in.
const BURN_W: usize = 128;
const BURN_H: usize = 112;

/// Por onde sai o som do jogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TvSound {
    /// O 3 em 1 ligado na TV: estéreo cheio, como sai do core.
    #[default]
    Stereo,
    /// O alto-falante da própria TV: pequeno, mono e abafado.
    Speaker,
}

/// O alto-falante da TV: soma os canais, corta graves e agudos (um cone
/// de 3 polegadas numa caixa de plástico) e satura de leve quando o volume
/// sobe.
#[derive(Debug, Default)]
pub struct TvSpeaker {
    hp_in: f32,
    hp_out: f32,
    lp1: f32,
    lp2: f32,
}

impl TvSpeaker {
    /// Processa `buf` (estéreo intercalado, `rate` Hz) no lugar.
    pub fn process(&mut self, buf: &mut [i16], rate: u32) {
        let rate = rate.max(8000) as f32;
        let hp = 1.0 / (1.0 + std::f32::consts::TAU * 220.0 / rate);
        let lp = (std::f32::consts::TAU * 3200.0 / rate).min(1.0);
        for p in buf.as_chunks_mut::<2>().0 {
            let mono = (p[0] as f32 + p[1] as f32) * 0.5;
            // Passa-altas de 1 polo: o cone não faz grave.
            self.hp_out = hp * (self.hp_out + mono - self.hp_in);
            self.hp_in = mono;
            // Dois passa-baixas: o agudo morre na caixa.
            self.lp1 += lp * (self.hp_out - self.lp1);
            self.lp2 += lp * (self.lp1 - self.lp2);
            // Ganho para compensar o grave perdido, com a saturação suave
            // do amplificador pequeno.
            let x = self.lp2 * 1.6 / 32768.0;
            let y = (x / (1.0 + x.abs() * 0.6)) * 32000.0;
            let s = y.clamp(-32000.0, 32000.0) as i16;
            p[0] = s;
            p[1] = s;
        }
    }
}

/// O burn-in: a média lenta do que fica parado na tela e o desgaste que
/// ela deixa no fósforo, numa grade baixa.
struct Burn {
    avg: Vec<f32>,
    wear: Vec<f32>,
    last: Instant,
    /// Os pixels RGBA do fantasma, reaproveitados entre as atualizações.
    rgba: Vec<u8>,
    tex: Option<Tex>,
    /// Há desgaste visível? (sem nada, nem desenha.)
    visible: bool,
}

impl Burn {
    fn new() -> Self {
        Self {
            avg: vec![0.0; BURN_W * BURN_H],
            wear: vec![0.0; BURN_W * BURN_H],
            last: Instant::now(),
            rgba: vec![0; BURN_W * BURN_H * 4],
            tex: None,
            visible: false,
        }
    }

    /// Um passo de `hours` horas com a imagem `luma` (a grade, 0..1):
    /// o que fica claro e parado desgasta, e o desgaste some devagar.
    fn step(&mut self, luma: &[f32], hours: f32) {
        // Em passos de no máximo ~1 minuto: com o tempo acelerado (teste)
        // o passo grande desestabilizaria a conta.
        let n = (hours * 60.0).ceil().max(1.0) as usize;
        let h = hours / n as f32;
        // A média segue a imagem em ~1 minuto: só o que fica parado marca.
        let follow = (h * 60.0).min(1.0);
        // Cerca de 2 horas para marcar forte; some com meia-vida de ~1 hora.
        let (grow, fade) = (h / 1.2, h / 1.5);
        for _ in 0..n.min(600) {
            for ((a, w), &l) in self.avg.iter_mut().zip(&mut self.wear).zip(luma) {
                *a += (l - *a) * follow;
                *w = (*w + grow * (*a - 0.3).max(0.0) - fade * *w).clamp(0.0, 1.0);
            }
        }
    }

    /// O fantasma em RGBA: só o desgaste ACIMA da média aparece (o tubo
    /// gasto por igual não marca nada), num cinza quente bem fraco.
    fn paint(&mut self) {
        let mean = self.wear.iter().sum::<f32>() / self.wear.len() as f32;
        let mut any = false;
        for (px, &w) in self.rgba.as_chunks_mut::<4>().0.iter_mut().zip(&self.wear) {
            let a = ((w - mean).max(0.0) * 0.25).min(0.13);
            any |= a > 0.01;
            *px = [196, 186, 164, (a * 255.0) as u8];
        }
        self.visible = any;
    }
}

/// Um passo do xorshift32: 0..1.
fn xorshift(rng: &mut u32) -> f32 {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 17;
    *rng ^= *rng << 5;
    (*rng >> 8) as f32 / (1u32 << 24) as f32
}

/// O que envelhece a TV, dentro do [`Cabinet`].
pub(super) struct Tube {
    pub sound: TvSound,
    /// A proporção da última imagem: a marca fica onde ela estava.
    pub aspect: f32,
    burn_on: bool,
    burn: Option<Burn>,
    /// Acelera o burn-in para testar (`POLYSTNX_BURN_RAPIDO=N`).
    burn_speed: f32,
    flyback: bool,
    out: Option<AudioOut>,
    buf: Vec<i16>,
    rng: u32,
    phase: f32,
    /// Os estalos do vidro ainda por vir, depois de ligar.
    ticks: Vec<Instant>,
    /// O estalo tocando: (envelope, fase, passo).
    tick: Option<(f32, f32, f32)>,
}

impl Tube {
    pub fn new() -> Self {
        let speed = std::env::var("POLYSTNX_BURN_RAPIDO").ok();
        let speed = speed.and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
        let mut me = Self {
            sound: TvSound::default(),
            aspect: 4.0 / 3.0,
            burn_on: false,
            burn: None,
            burn_speed: speed.max(1.0),
            flyback: false,
            out: None,
            buf: Vec::new(),
            rng: 0x1F2E_3D4C,
            phase: 0.0,
            ticks: Vec::new(),
            tick: None,
        };
        // O app abre com a TV ligando: o vidro também estala.
        me.schedule_ticks();
        me
    }

    /// Os estalos do vidro esquentando: uns dez nos primeiros minutos,
    /// cada vez mais espaçados.
    pub fn schedule_ticks(&mut self) {
        let now = Instant::now();
        let mut t = 2.0;
        self.ticks.clear();
        for k in 0..10 {
            t += 1.5 + (k * k) as f32 * 0.7 + xorshift(&mut self.rng) * 4.0;
            self.ticks.push(now + Duration::from_secs_f32(t));
        }
    }

    /// Amostra o quadro do jogo para o desgaste, uma vez por segundo.
    pub fn sample_frame(&mut self, frame: &FrameRef) {
        let fresh = |b: &Burn| b.last.elapsed() < Duration::from_secs(1);
        if !self.burn_on || self.burn.as_ref().is_some_and(fresh) {
            return;
        }
        let Some(luma) = luma_grid(frame) else {
            return;
        };
        let burn = self.burn.get_or_insert_with(Burn::new);
        let hours = burn.last.elapsed().as_secs_f32().min(5.0) / 3600.0 * self.burn_speed;
        burn.last = Instant::now();
        burn.step(&luma, hours);
        burn.paint();
        if let (Some(tex), true) = (&mut burn.tex, burn.visible) {
            let _ = tex.update(None, &burn.rgba, BURN_W * 4);
        }
    }

    /// Alimenta o som do aparelho (o flyback e os estalos), que não passa
    /// pelo volume. Sem nada a tocar, o stream fecha e a placa de som pode
    /// dormir; ele reabre no próximo estalo.
    fn feed(&mut self, audio: &AudioSubsystem, tv_on: bool, hidden: bool) {
        let now = Instant::now();
        if hidden {
            // Minimizada, a tela cai para 10 Hz e a fila esvaziaria entre um
            // quadro e outro. O que vencer escondido não toca depois.
            self.out = None;
            self.ticks.retain(|t| *t > now);
            return;
        }
        if tv_on && self.ticks.first().is_some_and(|t| now >= *t) {
            self.ticks.remove(0);
            let freq = 1800.0 + xorshift(&mut self.rng) * 2200.0;
            let amp = 0.5 + xorshift(&mut self.rng) * 0.5;
            self.tick = Some((amp, 0.0, std::f32::consts::TAU * freq / RATE as f32));
        }
        let whine = self.flyback && tv_on;
        if !whine && self.tick.is_none() {
            if self.out.as_ref().is_some_and(|a| a.queued_frames() == 0) {
                self.out = None;
            }
            return;
        }
        if self.out.is_none() {
            match AudioOut::new(audio, RATE) {
                Ok(a) => self.out = Some(a),
                Err(e) => {
                    log::warn!("som do tubo: {e}");
                    self.flyback = false;
                    self.tick = None;
                    return;
                }
            }
        }
        let queued = self.out.as_ref().map_or(0, |a| a.queued_frames());
        // ~60 ms na fila: o bastante para não engasgar entre quadros.
        let want = (RATE / 16) as usize;
        if queued < want {
            self.fill(want * 3 / 2 - queued, whine);
            if let Some(out) = &self.out {
                out.queue(&self.buf);
            }
        }
    }

    /// Gera `n` amostras estéreo no `buf`.
    fn fill(&mut self, n: usize, whine: bool) {
        let step = std::f32::consts::TAU * FLYBACK_HZ / RATE as f32;
        self.buf.clear();
        for _ in 0..n {
            let mut v = 0.0f32;
            if whine {
                self.phase = (self.phase + step) % std::f32::consts::TAU;
                v += self.phase.sin() * 140.0;
            }
            if let Some((env, ph, st)) = &mut self.tick {
                *ph += *st;
                v += ph.sin() * *env * 5200.0;
                *env *= 0.9955;
                if *env < 0.003 {
                    self.tick = None;
                }
            }
            self.buf.extend([v as i16; 2]);
        }
    }
}

/// O brilho do quadro (0..1) na grade do burn-in; `None` se ele é vazio.
fn luma_grid(frame: &FrameRef) -> Option<Vec<f32>> {
    let (w, h) = (frame.width as usize, frame.height as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let bpp = frame.format.bytes_per_pixel();
    let pitch = if frame.pitch == 0 {
        w * bpp
    } else {
        frame.pitch
    };
    let luma_at = |x: usize, y: usize| -> f32 {
        let i = y * pitch + x * bpp;
        let Some(px) = frame.pixels.get(i..i + bpp) else {
            return 0.0;
        };
        let (r, g, b) = match frame.format {
            PixelFormat::Rgb565 => {
                let v = u16::from_le_bytes([px[0], px[1]]);
                (
                    ((v >> 11) & 31) as f32 / 31.0,
                    ((v >> 5) & 63) as f32 / 63.0,
                    (v & 31) as f32 / 31.0,
                )
            }
            PixelFormat::Rgb1555 => {
                let v = u16::from_le_bytes([px[0], px[1]]);
                (
                    ((v >> 10) & 31) as f32 / 31.0,
                    ((v >> 5) & 31) as f32 / 31.0,
                    (v & 31) as f32 / 31.0,
                )
            }
            PixelFormat::Xrgb8888 => (
                px[2] as f32 / 255.0,
                px[1] as f32 / 255.0,
                px[0] as f32 / 255.0,
            ),
        };
        0.3 * r + 0.59 * g + 0.11 * b
    };
    let cell = |i: usize| ((i % BURN_W * 2 + 1) * w, (i / BURN_W * 2 + 1) * h);
    let grid = (0..BURN_W * BURN_H).map(|i| {
        let (x, y) = cell(i);
        luma_at(x / (2 * BURN_W), y / (2 * BURN_H))
    });
    Some(grid.collect())
}

impl Cabinet {
    pub fn tv_sound(&self) -> TvSound {
        self.tube.sound
    }

    pub fn set_tv_sound(&mut self, s: TvSound) {
        self.tube.sound = s;
    }

    pub fn set_flyback(&mut self, on: bool) {
        self.tube.flyback = on;
    }

    pub fn set_burn_in(&mut self, on: bool) {
        self.tube.burn_on = on;
        if !on {
            self.tube.burn = None;
        }
    }

    /// O som do aparelho, uma vez por quadro apresentado.
    pub(super) fn feed_tube_sound(&mut self) {
        // SAFETY: a janela é a do canvas, viva enquanto `self` vive.
        let flags = unsafe { sdl3::sys::video::SDL_GetWindowFlags(self.canvas.window().raw()) };
        let gone = sdl3::sys::video::SDL_WINDOW_MINIMIZED | sdl3::sys::video::SDL_WINDOW_HIDDEN;
        let hidden = (flags & gone) != 0;
        let on = self.tv_on();
        self.tube.feed(&self.audio, on, hidden);
    }

    /// A marca no fósforo, por cima do que estiver no vidro: ela é do tubo e
    /// aparece também na estante e nos menus.
    pub(super) fn draw_burn(&mut self) {
        if !self.tv_on() || !self.tube.burn.as_ref().is_some_and(|b| b.visible) {
            return;
        }
        self.ensure_mesh(fit_aspect_in(self.screen, self.tube.aspect));
        let Some(burn) = self.tube.burn.as_mut() else {
            return;
        };
        if burn.tex.is_none() {
            let (w, h) = (BURN_W as u32, BURN_H as u32);
            let made = self
                .canvas
                .create_texture_streaming(SdlFormat::RGBA32, w, h);
            let Ok(mut tex) = made else {
                return;
            };
            tex.set_blend_mode(BlendMode::Blend);
            tex.set_scale_mode(SdlScaleMode::Linear);
            let _ = tex.update(None, &burn.rgba, BURN_W * 4);
            burn.tex = Some(Tex::new(tex));
        }
        if let (Some(tex), Some(mesh)) = (&burn.tex, &self.mesh) {
            let _ = self
                .canvas
                .render_geometry(&mesh.verts, Some(tex), &mesh.indices[..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burn_marks_what_stays_still_and_fades() {
        let mut b = Burn::new();
        // Metade da tela clara e parada (o HUD), metade escura.
        let luma: Vec<f32> = (0..BURN_W * BURN_H)
            .map(|i| if i < BURN_W * 10 { 0.95 } else { 0.1 })
            .collect();
        for _ in 0..180 {
            b.step(&luma, 1.0 / 60.0); // 3 horas, de minuto em minuto
        }
        b.paint();
        assert!(b.visible);
        assert!(b.rgba[3] > 20, "o HUD marcou");
        assert_eq!(b.rgba[BURN_W * 50 * 4 + 3], 0, "o resto não");
        let dark = vec![0.1; BURN_W * BURN_H];
        for _ in 0..360 {
            b.step(&dark, 1.0 / 60.0); // 6 horas em outro jogo
        }
        b.paint();
        assert!(b.rgba[3] < 8, "sumiu com o tempo");
    }

    #[test]
    fn speaker_is_mono_and_cuts_the_bass() {
        let mut sp = TvSpeaker::default();
        let rate = 32_000;
        // 40 Hz só na esquerda: no alto-falante sai mono e quase nada.
        let mut buf: Vec<i16> = (0..rate)
            .flat_map(|i| {
                let s = ((i as f32 * 40.0 / rate as f32 * std::f32::consts::TAU).sin() * 20000.0)
                    as i16;
                [s, 0]
            })
            .collect();
        sp.process(&mut buf, rate as u32);
        let tail = &buf[buf.len() / 2..];
        assert!(tail.chunks(2).all(|p| p[0] == p[1]));
        let peak = tail.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(peak < 4000, "grave passou: {peak}");
    }

    #[test]
    fn the_grid_reads_the_frame_where_it_is() {
        // Metade de cima branca, metade de baixo preta.
        let (w, h) = (320usize, 240usize);
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| [if i < w * h / 2 { 255 } else { 0 }; 4])
            .collect();
        let frame = FrameRef {
            pixels: &px,
            width: w as u32,
            height: h as u32,
            pitch: 0,
            format: PixelFormat::Xrgb8888,
        };
        let luma = luma_grid(&frame).unwrap();
        assert!(luma[0] > 0.99 && luma[BURN_W * (BURN_H / 2) - 1] > 0.99);
        assert_eq!(luma[BURN_W * BURN_H / 2], 0.0);
        assert_eq!(luma.len(), BURN_W * BURN_H);
    }

    #[test]
    fn a_tick_dies_out_and_the_whine_stays_quiet() {
        let mut t = Tube::new();
        t.tick = Some((1.0, 0.0, 0.3));
        t.fill(RATE as usize / 4, false);
        assert!(t.tick.is_none(), "o estalo acaba em menos de 250 ms");
        assert!(t.buf.iter().any(|s| s.unsigned_abs() > 2000));
        t.fill(4800, true);
        assert!(t.buf.iter().all(|s| s.unsigned_abs() <= 140));
        assert!(t.buf.iter().any(|s| s.unsigned_abs() > 100));
    }
}
