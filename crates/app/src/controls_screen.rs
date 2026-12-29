//! A seção "controles" das configurações: o controle do console desenhado na
//! TV, com a tecla ou o botão de cada um dos 14, para o teclado e para cada
//! um dos dois controles. Dá para trocar um a um, configurar tudo em
//! sequência, testar ao vivo e voltar ao padrão.
//!
//! Trocar um botão que já era de outra ação **troca** as duas, e a tela avisa
//! embaixo do desenho.

use std::cell::Cell;
use std::time::{Duration, Instant};

use polystnx_platform::kit::{self, hex, Box4, Pen, Rgb};
use polystnx_platform::{
    tr, GamepadBtn, GamepadInfo, KeyMap, MenuInput, PadButton, PadFamily, PadInput, PadMap,
    Platform, Ui, MAX_PORTS,
};

use crate::config::Config;
use crate::shelf_view::inside;

/// A ordem em que os botões aparecem: a de quem olha o controle.
const ORDER: [PadButton; 14] = [
    PadButton::Up,
    PadButton::Down,
    PadButton::Left,
    PadButton::Right,
    PadButton::X,
    PadButton::A,
    PadButton::B,
    PadButton::Y,
    PadButton::L,
    PadButton::R,
    PadButton::L2,
    PadButton::R2,
    PadButton::Start,
    PadButton::Select,
];

const ROW_DEVICE: usize = 0;
const ROW_FIRST_BUTTON: usize = 1;
const ROW_WIZARD: usize = ROW_FIRST_BUTTON + ORDER.len();
const ROW_TEST: usize = ROW_WIZARD + 1;
const ROW_RESET: usize = ROW_TEST + 1;
pub(crate) const ROWS: usize = ROW_RESET + 1;

/// O teclado e cada controle.
const DEVICES: usize = 1 + MAX_PORTS;

/// Quanto tempo o aviso embaixo do controle fica na tela.
const NOTICE_FOR: Duration = Duration::from_secs(4);
/// Segurar B por este tempo cancela a captura: quem só tem o controle não
/// tem Esc.
const HOLD_CANCEL: Duration = Duration::from_millis(1000);
/// Sem nenhum botão em tanto tempo, a captura se cancela sozinha.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(5);

const EAST: PadInput = PadInput::Button(GamepadBtn::East);

/// O B do controle durante a captura. Ele também pode ser o botão que se
/// quer gravar, então só vale ao soltar: rápido grava, segurado cancela.
#[derive(Debug, Default)]
struct BHold {
    since: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BHoldAct {
    None,
    Holding,
    Tap,
    Cancel,
}

impl BHold {
    /// `pressed`: B desceu neste quadro; `held`: está para baixo agora.
    fn step(&mut self, pressed: bool, held: bool, now: Instant) -> BHoldAct {
        let Some(t) = self.since else {
            if !pressed {
                return BHoldAct::None;
            }
            self.since = Some(now);
            return BHoldAct::Holding;
        };
        let act = if !held {
            BHoldAct::Tap
        } else if now.duration_since(t) >= HOLD_CANCEL {
            BHoldAct::Cancel
        } else {
            return BHoldAct::Holding;
        };
        self.since = None;
        act
    }

    /// Quanto do tempo de cancelar já passou (0..=1).
    fn progress(&self, now: Instant) -> Option<f32> {
        let t = self.since?;
        Some((now.duration_since(t).as_secs_f32() / HOLD_CANCEL.as_secs_f32()).min(1.0))
    }
}

pub(crate) struct ControlsScreen {
    pub sel: usize,
    /// O aparelho sendo mapeado: 0 = teclado, 1.. = controle `n`.
    device: usize,
    /// Esperando o botão desta ação, e desde quando.
    awaiting: Option<(PadButton, Instant)>,
    /// O "configurar tudo": ao gravar um botão, segue para o próximo.
    wizard: bool,
    /// Testando: todo botão só acende no desenho; nada navega.
    testing: bool,
    notice: Option<(String, Instant)>,
    /// O primeiro toque em "restaurar padrão" só arma; o segundo restaura.
    reset_armed: Option<Instant>,
    b_hold: BHold,
    /// O último desenho: o clique acha a tecla nele.
    last: Cell<Option<Layout>>,
}

impl ControlsScreen {
    pub fn new() -> Self {
        Self {
            sel: 0,
            device: 0,
            awaiting: None,
            wizard: false,
            testing: false,
            notice: None,
            reset_armed: None,
            b_hold: BHold::default(),
            last: Cell::new(None),
        }
    }

    /// Gravando um botão ou testando: a tela pede as teclas cruas e a
    /// navegação para.
    pub fn capturing(&self) -> bool {
        self.awaiting.is_some() || self.testing
    }

    /// Larga qualquer captura (ao sair da seção).
    pub fn cancel(&mut self) {
        self.awaiting = None;
        self.b_hold = BHold::default();
        self.wizard = false;
        self.testing = false;
    }

    fn say(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), Instant::now()));
    }

    /// Esquerda/direita: na linha do aparelho, troca o aparelho.
    pub fn adjust(&mut self, right: bool) {
        if self.sel == ROW_DEVICE {
            let step = if right { 1 } else { DEVICES - 1 };
            self.device = (self.device + step) % DEVICES;
            self.reset_armed = None;
        }
    }

    pub fn activate(&mut self, plat: &mut Platform, cfg: &mut Config) {
        match self.sel {
            ROW_DEVICE => self.adjust(true),
            ROW_TEST => self.testing = true,
            ROW_RESET => self.reset(plat, cfg),
            row => {
                if self.device > 0 && plat.gamepad_slots().len() < self.device {
                    let n = self.device;
                    self.say(tr!(
                        format!("plug in controller {n} first"),
                        format!("conecte o controle {n} antes")
                    ));
                    return;
                }
                self.wizard = row == ROW_WIZARD;
                if self.wizard {
                    self.sel = ROW_FIRST_BUTTON;
                }
                self.awaiting = Some((ORDER[self.sel - ROW_FIRST_BUTTON], Instant::now()));
                self.b_hold = BHold::default();
            }
        }
    }

    fn reset(&mut self, plat: &mut Platform, cfg: &mut Config) {
        let armed = self.reset_armed.take();
        if !armed.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            self.reset_armed = Some(Instant::now());
            self.say(tr!(
                "press again to restore the defaults",
                "aperte de novo para restaurar o padrão"
            ));
            return;
        }
        match self.device {
            0 => cfg.keymap = KeyMap::defaults(),
            n => {
                *pad_map_mut(cfg, n) = PadMap::defaults();
                plat.set_pad_map(n - 1, PadMap::defaults());
            }
        }
        let _ = cfg.save();
        self.say(tr!("defaults restored", "padrão restaurado"));
    }

    /// Um quadro capturando: grava o que chegou, ou sai do teste.
    pub fn on_capture(&mut self, plat: &mut Platform, cfg: &mut Config, m: &MenuInput) {
        if m.capture_cancelled || m.click.is_some() {
            return self.cancel();
        }
        if self.testing {
            // Quem está só no controle não tem Esc.
            let live = plat.live_buttons(&cfg.keymap)[self.device];
            if live[PadButton::Start as usize] && live[PadButton::Select as usize] {
                self.testing = false;
            }
            return;
        }
        let Some((b, since)) = self.awaiting else {
            return;
        };
        if since.elapsed() >= CAPTURE_TIMEOUT {
            self.cancel();
            return self.say(tr!(
                "no button pressed, nothing changed",
                "nenhum botão apertado, nada mudou"
            ));
        }
        let bound = match self.device {
            0 => m.captured_key.as_deref().and_then(|name| {
                let moved = cfg.keymap.bind_pad(name, b);
                moved.map(|moved| (moved, key_label(name))).ok()
            }),
            n => self.capture_pad(plat, cfg, m, n, b),
        };
        let Some((moved, input)) = bound else { return };
        let _ = cfg.save();
        if let Some(other) = moved {
            let (now, other) = (self.binding(plat, cfg, other), action_name(other));
            self.say(tr!(
                format!("{input} was {other}: {other} moved to {now}"),
                format!("{input} era do {other}: o {other} foi para {now}")
            ));
        }
        let next = ORDER.iter().position(|&o| o == b).unwrap_or(0) + 1;
        if self.wizard && next < ORDER.len() {
            self.sel = ROW_FIRST_BUTTON + next;
            self.awaiting = Some((ORDER[next], Instant::now()));
            return;
        }
        if self.wizard {
            self.say(tr!("all set!", "pronto, tudo configurado!"));
        }
        self.awaiting = None;
        self.wizard = false;
    }

    /// O botão apertado no controle `n` para a ação `b`, já gravado no mapa.
    fn capture_pad(
        &mut self,
        plat: &mut Platform,
        cfg: &mut Config,
        m: &MenuInput,
        n: usize,
        b: PadButton,
    ) -> Option<(Option<PadButton>, String)> {
        let port = n - 1;
        let pressed = m.captured_pad == Some(EAST) && m.captured_pad_port == Some(port);
        let held = plat.pad_input_held(port, EAST);
        let input = match self.b_hold.step(pressed, held, Instant::now()) {
            BHoldAct::Holding => return None,
            BHoldAct::Cancel => {
                self.cancel();
                self.say(tr!("nothing changed", "nada mudou"));
                return None;
            }
            BHoldAct::Tap => EAST,
            BHoldAct::None => {
                let (input, from) = (m.captured_pad?, m.captured_pad_port? + 1);
                if input == PadInput::Button(GamepadBtn::Guide) {
                    self.say(tr!(
                        "that button belongs to the system",
                        "esse botão é do sistema"
                    ));
                    return None;
                }
                if from != n {
                    self.say(tr!(
                        format!("that was controller {from}: press it on controller {n}"),
                        format!("esse foi o controle {from}: aperte no controle {n}")
                    ));
                    return None;
                }
                input
            }
        };
        let moved = pad_map_mut(cfg, n).bind(&input.name(), b).ok()?;
        plat.set_pad_map(port, pad_map(cfg, n).clone());
        Some((moved, pad_label(input, family_of(&plat.gamepad_slots(), n))))
    }

    /// A tecla ou o botão de uma ação, como cabe na plaquinha.
    fn binding(&self, plat: &Platform, cfg: &Config, b: PadButton) -> String {
        let name = match self.device {
            0 => cfg.keymap.key_for(b).map(|k| key_label(&k.name())),
            n => {
                let family = family_of(&plat.gamepad_slots(), n);
                pad_map(cfg, n).input_for(b).map(|i| pad_label(i, family))
            }
        };
        name.unwrap_or_else(|| "–".to_string())
    }

    /// A linha sob um ponto do vidro, pelo último desenho.
    pub fn row_at(&self, at: (f32, f32)) -> Option<usize> {
        self.last.get()?.row_at(at)
    }

    pub fn draw(&self, p: &mut Pen, plat: &Platform, cfg: &Config) {
        let slots = plat.gamepad_slots();
        let live = plat.live_buttons(&cfg.keymap)[self.device];
        let awaiting = self.awaiting.map(|(b, _)| b);
        let caps = ORDER.map(|b| {
            if awaiting != Some(b) {
                self.binding(plat, cfg, b)
            } else if self.device == 0 {
                tr!("press a key…", "aperte uma tecla…").to_string()
            } else {
                tr!("press a button…", "aperte um botão…").to_string()
            }
        });
        let devices: [String; DEVICES] = std::array::from_fn(device_name);
        let extras = self.extra_labels();
        let lay = layout(p, &caps, &devices, &extras);
        self.last.set(Some(lay));

        // O seletor do aparelho, à direita do título.
        let (bx, by, bw, bh) = lay.device_box;
        if self.sel == ROW_DEVICE {
            let ring = (bx - 2.0, by - 2.0, bw + 4.0, bh + 4.0);
            p.rr(ring, 11.0, kit::BLUE);
        }
        p.border(lay.device_box, 9.0, 1.0, kit::TILE_EDGE, kit::TILE);
        for (n, name) in devices.iter().enumerate() {
            let b = lay.devices[n];
            let st = if n == self.device {
                p.rr(b, 6.0, hex(0x3a3631));
                Ui::new(13.0, kit::INK).semi()
            } else if n == 0 || n <= slots.len() {
                Ui::new(13.0, hex(0xa8a29a))
            } else {
                Ui::new(13.0, hex(0x6b665f))
            };
            p.center(b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, st, name);
        }

        let chosen = (ROW_FIRST_BUTTON..ROW_WIZARD).contains(&self.sel);
        let lit = awaiting.or(chosen.then(|| ORDER[self.sel.max(1) - ROW_FIRST_BUTTON]));
        draw_gamepad(p, lit, &live);
        for (i, &b) in ORDER.iter().enumerate() {
            let on = lit == Some(b);
            let chip = lay.chips[i];
            // As quatro setas dividem uma linha só, que sai da última.
            let arrows = &ORDER[..4];
            let bright = on || b == PadButton::Right && lit.is_some_and(|l| arrows.contains(&l));
            let path = lead_path(b, chip.0, chip.2);
            if let Some(&(x, y)) = path.last() {
                let c = if bright {
                    kit::BLUE_TEXT
                } else {
                    hex(0x6f6a63)
                };
                p.stroke(&[path], 1.2, c);
                p.disc(x, y, 3.0, c);
            }
            let (edge, fill, ink) = if on {
                (kit::BLUE_TEXT, hex(0x1f2f4a), hex(0xe3edfc))
            } else {
                (hex(0x3d3934), hex(0x24211e), kit::TEXT)
            };
            p.border(chip, 6.0, 1.2, edge, fill);
            let ink = if live[b as usize] { hex(0xffd65a) } else { ink };
            let (cx, mid) = (chip.0 + chip.2 / 2.0, chip.1 + chip.3 / 2.0);
            p.center(cx, mid, Ui::new(12.0, ink).semi(), &caps[i]);
        }

        // Os nomes: à esquerda e à direita das teclas de fora, e embaixo das
        // três do meio.
        let label = Ui::new(12.0, hex(0x8a857e)).bold().track(1.0 / 12.0);
        for (name, y) in [
            ("L2", 34.0),
            ("L1", 70.0),
            (tr!("D-PAD", "DIRECIONAL"), 166.0),
        ] {
            p.mid(OX + 10.0, TOP + y, label, name);
        }
        for (name, y) in [("R2", 34.0), ("R1", 70.0)] {
            p.right(OX + 710.0, TOP + y, label, name);
        }
        for (b, y) in [
            (PadButton::X, 132.0),
            (PadButton::A, 182.0),
            (PadButton::B, 232.0),
        ] {
            symbol(p, b, (OX + 701.0, TOP + y), 5.0, label.color);
        }
        for (name, x) in [("SELECT", 288.0), ("START", 378.0)] {
            p.center(OX + x, TOP + 360.0, label, name);
        }
        let square = (OX + 452.0, TOP + 360.0);
        symbol(p, PadButton::Y, square, 5.0, label.color);

        for (k, text) in extras.iter().enumerate() {
            let b = lay.extras[k];
            let (edge, fill) = if self.sel == ROW_WIZARD + k {
                (kit::BLUE_TEXT, hex(0x1f2f4a))
            } else {
                (hex(0x3d3934), kit::TILE)
            };
            p.border(b, 8.0, 1.0, edge, fill);
            let st = Ui::new(13.0, hex(0xe8e3db));
            p.center(b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, st, text);
        }
        if let Some((s, c)) = self.status_line() {
            let y = lay.extras[0].1 + lay.extras[0].3 + 19.0;
            p.mid(OX, y, Ui::new(13.0, c), &s);
        }
    }

    fn extra_labels(&self) -> [&'static str; 3] {
        [
            tr!("Set up all, one by one", "Configurar tudo, um a um"),
            if self.testing {
                tr!("Testing…", "Testando…")
            } else {
                tr!("Test buttons", "Testar botões")
            },
            tr!("Restore defaults", "Restaurar padrão"),
        ]
    }

    /// O teste, a captura (com como cancelar) ou o último aviso.
    fn status_line(&self) -> Option<(String, Rgb)> {
        if self.testing {
            let s = tr!(
                "press any button; esc, a click or start + select leave",
                "aperte qualquer botão; esc, um clique ou start + select saem"
            );
            return Some((s.to_string(), kit::BLUE_TEXT));
        }
        if let Some((b, since)) = self.awaiting {
            let left = CAPTURE_TIMEOUT.saturating_sub(since.elapsed()).as_secs() + 1;
            let name = action_name(b);
            let what = match self.device {
                0 => tr!(
                    format!("press the key for {name}"),
                    format!("aperte a tecla do {name}")
                ),
                n => tr!(
                    format!("press the button for {name} on controller {n}"),
                    format!("aperte o botão do {name} no controle {n}")
                ),
            };
            let out = match (self.device, self.b_hold.progress(Instant::now())) {
                (0, _) => tr!(
                    format!("esc cancels, or wait {left} s"),
                    format!("esc cancela, ou espere {left} s")
                ),
                (_, Some(done)) => {
                    let pct = (done * 100.0) as u32;
                    tr!(
                        format!("keep holding B to cancel… {pct}%"),
                        format!("segure o B para cancelar… {pct}%")
                    )
                }
                (_, None) => tr!(
                    format!("hold B to cancel, or wait {left} s"),
                    format!("segure o B para cancelar, ou espere {left} s")
                ),
            };
            return Some((format!("{what} ({out})"), kit::BLUE_TEXT));
        }
        let (s, at) = self.notice.as_ref()?;
        (at.elapsed() < NOTICE_FOR).then(|| (s.clone(), hex(0xf0966e)))
    }
}

fn device_name(n: usize) -> String {
    match n {
        0 => tr!("keyboard", "teclado").to_string(),
        n => tr!(format!("controller {n}"), format!("controle {n}")),
    }
}

/// A caixa do desenho dentro do vidro: 716 de largura, centrada.
const OX: f32 = (kit::GLASS_W - 716.0) / 2.0;
const TOP: f32 = 100.0;

/// Onde cada coisa da tela fica: os aparelhos do seletor, uma plaquinha por
/// botão (na ordem de `ORDER`) e as três ações.
#[derive(Clone, Copy, Debug)]
struct Layout {
    device_box: Box4,
    devices: [Box4; DEVICES],
    chips: [Box4; 14],
    extras: [Box4; 3],
}

impl Layout {
    fn row_at(&self, at: (f32, f32)) -> Option<usize> {
        let find = |list: &[Box4]| list.iter().position(|&b| inside(b, at));
        if inside(self.device_box, at) {
            return Some(ROW_DEVICE);
        }
        find(&self.chips)
            .map(|i| ROW_FIRST_BUTTON + i)
            .or_else(|| find(&self.extras).map(|k| ROW_WIZARD + k))
    }
}

fn layout(p: &Pen, caps: &[String; 14], devices: &[String; DEVICES], extras: &[&str; 3]) -> Layout {
    let cap_w = |s: &str| p.measure(Ui::new(12.0, kit::INK).semi(), s) + 22.0;
    let mut chips = [(0.0, 0.0, 0.0, 24.0); 14];
    let mut arrow_x = OX + 10.0;
    for (i, &b) in ORDER.iter().enumerate() {
        let w = cap_w(&caps[i]).round();
        let (left, right) = (OX + 32.0, OX + 686.0 - w);
        let mid = |cx: f32| (OX + cx - w / 2.0).round();
        let (x, y) = match b {
            PadButton::L2 => (left, 22.0),
            PadButton::L => (left, 58.0),
            PadButton::R2 => (right, 22.0),
            PadButton::R => (right, 58.0),
            PadButton::X => (right, 120.0),
            PadButton::A => (right, 170.0),
            PadButton::B => (right, 220.0),
            PadButton::Select => (mid(288.0), 320.0),
            PadButton::Start => (mid(378.0), 320.0),
            PadButton::Y => (mid(452.0), 320.0),
            _ => {
                let x = arrow_x;
                arrow_x += w + 4.0;
                (x, 184.0)
            }
        };
        chips[i] = (x, TOP + y, w, 24.0);
    }

    let seg = |s: &String| (p.measure(Ui::new(13.0, kit::INK).semi(), s) + 28.0).round();
    let total: f32 = devices.iter().map(|s| seg(s) + 4.0).sum::<f32>() + 4.0;
    let box_x = OX + 716.0 - total;
    let mut x = box_x + 4.0;
    let devs = std::array::from_fn(|n| {
        let b = (x, 56.0, seg(&devices[n]), 28.0);
        x += b.2 + 4.0;
        b
    });

    let w = extras.map(|s| (p.measure(Ui::new(13.0, kit::INK), s) + 30.0).round());
    let button = |x: f32, w: f32| (x, 484.0, w, 36.0);
    Layout {
        device_box: (box_x, 52.0, total, 36.0),
        devices: devs,
        chips,
        extras: [
            button(OX, w[0]),
            button(OX + w[0] + 10.0, w[1]),
            button(OX + 716.0 - w[2], w[2]),
        ],
    }
}

/// O caminho da linha de uma tecla (que começa em `kx`, com `kw` de largura)
/// até o botão dela; o último ponto é o da bolinha.
fn lead_path(b: PadButton, kx: f32, kw: f32) -> Vec<(f32, f32)> {
    let (l, r) = (kx - OX - 8.0, kx - OX + kw + 9.0);
    let pts = match b {
        PadButton::L2 => vec![(r, 34.0), (238.0, 34.0), (238.0, 59.0)],
        PadButton::L => vec![(r, 70.0), (196.0, 70.0), (208.0, 86.0)],
        PadButton::R2 => vec![(l, 34.0), (478.0, 34.0), (478.0, 59.0)],
        PadButton::R => vec![(l, 70.0), (520.0, 70.0), (508.0, 86.0)],
        PadButton::X => vec![(l, 132.0), (495.0, 133.0)],
        PadButton::A => vec![(l, 182.0), (524.0, 164.0)],
        PadButton::B => vec![(l, 232.0), (495.0, 194.0)],
        PadButton::Select => vec![(300.0, 312.0), (338.0, 270.0), (338.0, 176.0)],
        PadButton::Start => vec![(378.0, 312.0), (378.0, 176.0)],
        PadButton::Y => vec![(452.0, 312.0), (450.0, 180.0)],
        PadButton::Right => vec![(r, 196.0), (194.0, 172.0)],
        _ => Vec::new(),
    };
    pts.into_iter().map(|(x, y)| (OX + x, TOP + y)).collect()
}

/// O controle, em cinza: o botão `lit` acende em azul e os `pressed`
/// clareiam.
fn draw_gamepad(p: &mut Pen, lit: Option<PadButton>, pressed: &[bool; 14]) {
    let p = &mut p.sub(OX + 134.0, TOP + 58.0, 0.8);
    let shade = |b: PadButton, base: Rgb, down: Rgb| {
        if lit == Some(b) {
            kit::BLUE
        } else if pressed[b as usize] {
            down
        } else {
            base
        }
    };

    // Os quatro ombros, atrás da carcaça: o L2 e o R2 mais ao fundo.
    let small = |px: f32, c: Rgb| Ui::new(px, c).bold();
    for (l2, l1, cx, names) in [
        (PadButton::L2, PadButton::L, 130.0, ["L2", "L1"]),
        (PadButton::R2, PadButton::R, 430.0, ["R2", "R1"]),
    ] {
        let c = shade(l2, hex(0x7d7c83), hex(0xb6b5bc));
        p.rr((cx - 42.0, -8.0, 84.0, 46.0), 12.0, c);
        p.center(cx, 8.0, small(12.0, hex(0x3a393e)), names[0]);
        let c = shade(l1, hex(0x9c9ba2), hex(0xc8c7ce));
        p.rr((cx - 54.0, 20.0, 108.0, 50.0), 16.0, c);
        p.center(cx, 38.0, small(12.0, hex(0x4a494f)), names[1]);
    }

    // A carcaça: as duas asas, o miolo, o apoio dos analógicos e os cabos.
    let body: [kit::Limb; 7] = [
        [(130.0, 130.0, 80.0); 2],
        [(430.0, 130.0, 80.0); 2],
        [(170.0, 118.0, 58.0), (390.0, 118.0, 58.0)],
        [(208.0, 192.0, 44.0); 2],
        [(352.0, 192.0, 44.0); 2],
        [(112.0, 150.0, 62.0), (62.0, 284.0, 36.0)],
        [(448.0, 150.0, 62.0), (498.0, 284.0, 36.0)],
    ];
    for grow in [10.0, 6.0, 2.0] {
        let shadow = body.map(|l| l.map(|(x, y, r)| (x, y + 9.0, r + grow)));
        p.blob(&shadow, 18.0, ((0, 0, 0), (0, 0, 0)), 46);
    }
    p.blob(&body, 18.0, (hex(0xf0eff3), hex(0xd2d1d8)), 255);
    let inner = body.map(|l| l.map(|(x, y, r)| (x, y + 1.2, r - 1.4)));
    p.blob(&inner, 18.0, (hex(0xdcdbe0), hex(0xb7b6bd)), 255);

    // O direcional: quatro teclas soltas, com a ponta para o meio.
    p.disc(130.0, 130.0, 56.0, hex(0xb0afb6));
    p.disc(130.0, 130.0, 54.5, hex(0xc3c2c9));
    for (b, dx, dy) in [
        (PadButton::Up, 0.0, -1.0),
        (PadButton::Down, 0.0, 1.0),
        (PadButton::Left, -1.0, 0.0),
        (PadButton::Right, 1.0, 0.0),
    ] {
        let c = shade(b, hex(0x3a393e), hex(0x8d8c93));
        let at = |along: f32, across: f32| {
            (
                130.0 + dx * along - dy * across,
                130.0 + dy * along + dx * across,
            )
        };
        let (cx, cy) = at(32.0, 0.0);
        p.rr((cx - 13.0, cy - 13.0, 26.0, 26.0), 4.0, c);
        let tip = at(7.0, 0.0);
        p.quad([at(22.0, -13.0), at(22.0, 13.0), tip, tip], c, 255);
    }

    // SELECT, START e o ANALOG com a luz.
    let c = shade(PadButton::Select, hex(0x55545a), hex(0xa09fa6));
    p.rr((234.0, 106.0, 24.0, 12.0), 2.0, c);
    let c = shade(PadButton::Start, hex(0x55545a), hex(0xa09fa6));
    let tip = (328.0, 112.0);
    p.quad([(304.0, 104.0), tip, tip, (304.0, 120.0)], c, 255);
    let st = Ui::new(9.5, hex(0x74737a)).semi().track(0.08);
    p.center(246.0, 129.0, st, "SELECT");
    p.center(314.0, 129.0, st, "START");
    p.disc(280.0, 158.0, 8.0, hex(0x8f8e95));
    p.disc(280.0, 157.0, 6.6, hex(0xa6a5ac));
    p.rr((275.0, 142.0, 10.0, 4.0), 2.0, hex(0xc9362f));
    let brand = Ui::new(12.0, hex(0x8f8e95)).bold().track(0.22);
    p.center(280.0, 82.0, brand, "POLYSTNX");

    for cx in [208.0, 352.0] {
        p.disc(cx, 194.0, 38.0, hex(0x9a99a0));
        p.disc(cx, 194.0, 35.0, hex(0x2b2a2e));
        p.disc(cx, 191.0, 28.0, hex(0x4a494f));
        p.disc(cx, 191.0, 24.0, hex(0x3c3b40));
        p.disc(cx, 193.0, 19.0, hex(0x46454a));
    }

    // Os quatro botões de ação, cada símbolo na cor dele.
    p.disc(430.0, 130.0, 62.0, hex(0xb0afb6));
    p.disc(430.0, 130.0, 60.5, hex(0xc3c2c9));
    for (b, x, y, ink) in [
        (PadButton::X, 430.0, 94.0, hex(0x4fc08d)),
        (PadButton::A, 466.0, 130.0, hex(0xe8655a)),
        (PadButton::B, 430.0, 166.0, hex(0x7fa8ee)),
        (PadButton::Y, 394.0, 130.0, hex(0xe08cc0)),
    ] {
        if lit == Some(b) {
            p.disc(x, y, 22.5, kit::BLUE);
        }
        p.disc(x, y, 18.5, hex(0x232226));
        let face = if pressed[b as usize] {
            hex(0x77767d)
        } else {
            hex(0x3a393e)
        };
        p.disc(x, y - 0.8, 17.0, face);
        symbol(p, b, (x, y - 0.8), 8.0, ink);
    }
}

/// O símbolo de um botão de ação, com `r` do meio à ponta.
fn symbol(p: &mut Pen, b: PadButton, (cx, cy): (f32, f32), r: f32, c: Rgb) {
    let at = |x: f32, y: f32| (cx + x * r, cy + y * r);
    let lines = match b {
        PadButton::X => {
            let top = at(0.0, -0.95);
            vec![vec![top, at(0.98, 0.72), at(-0.98, 0.72), top]]
        }
        PadButton::A => {
            let ring = (0..=32).map(|i| {
                let a = i as f32 / 32.0 * std::f32::consts::TAU;
                at(0.95 * a.cos(), 0.95 * a.sin())
            });
            vec![ring.collect()]
        }
        PadButton::B => vec![
            vec![at(-0.8, -0.8), at(0.8, 0.8)],
            vec![at(-0.8, 0.8), at(0.8, -0.8)],
        ],
        _ => {
            let s = 0.82;
            vec![vec![at(-s, -s), at(s, -s), at(s, s), at(-s, s), at(-s, -s)]]
        }
    };
    p.stroke(&lines, r * 0.24, c);
}

fn pad_map(cfg: &Config, device: usize) -> &PadMap {
    if device == 2 {
        &cfg.padmap2
    } else {
        &cfg.padmap
    }
}

fn pad_map_mut(cfg: &mut Config, device: usize) -> &mut PadMap {
    if device == 2 {
        &mut cfg.padmap2
    } else {
        &mut cfg.padmap
    }
}

fn family_of(slots: &[GamepadInfo], device: usize) -> PadFamily {
    slots
        .get(device.wrapping_sub(1))
        .map_or(PadFamily::Generic, |i| i.family)
}

/// O nome de cada botão do console, como as mensagens falam dele.
fn action_name(b: PadButton) -> &'static str {
    match b {
        PadButton::Up => tr!("Up", "Cima"),
        PadButton::Down => tr!("Down", "Baixo"),
        PadButton::Left => tr!("Left", "Esquerda"),
        PadButton::Right => tr!("Right", "Direita"),
        PadButton::X => tr!("Triangle", "Triângulo"),
        PadButton::A => tr!("Circle", "Bola"),
        PadButton::B => tr!("Cross", "Xis"),
        PadButton::Y => tr!("Square", "Quadrado"),
        PadButton::L => "L1",
        PadButton::R => "R1",
        PadButton::L2 => "L2",
        PadButton::R2 => "R2",
        PadButton::Start => "Start",
        PadButton::Select => "Select",
    }
}

/// O nome curto de uma tecla do SDL.
fn key_label(sdl: &str) -> String {
    match sdl {
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        "Return" => "Enter",
        "Space" => tr!("Space", "Espaço"),
        "Left Shift" => tr!("Left Shift", "Shift esquerdo"),
        "Right Shift" => tr!("Right Shift", "Shift direito"),
        "Left Ctrl" => tr!("Left Ctrl", "Ctrl esquerdo"),
        "Right Ctrl" => tr!("Right Ctrl", "Ctrl direito"),
        "Left Alt" => tr!("Left Alt", "Alt esquerdo"),
        "Right Alt" => tr!("Right Alt", "Alt direito"),
        "Left GUI" => tr!("Left Cmd", "Cmd esquerdo"),
        "Right GUI" => tr!("Right Cmd", "Cmd direito"),
        other => other,
    }
    .to_string()
}

/// O nome impresso no botão do controle, conforme o fabricante.
fn pad_label(input: PadInput, family: PadFamily) -> String {
    let face = |xbox: &'static str, ps: &'static str, nin: &'static str| match family {
        PadFamily::PlayStation => ps,
        PadFamily::Nintendo => nin,
        PadFamily::Xbox | PadFamily::Generic => xbox,
    };
    let btn = match input {
        PadInput::LeftTrigger => return face("LT", "L2", "ZL").to_string(),
        PadInput::RightTrigger => return face("RT", "R2", "ZR").to_string(),
        PadInput::Button(btn) => btn,
    };
    match btn {
        GamepadBtn::South => face("A", tr!("Cross", "Xis"), "B"),
        GamepadBtn::East => face("B", tr!("Circle", "Bola"), "A"),
        GamepadBtn::West => face("X", tr!("Square", "Quadrado"), "Y"),
        GamepadBtn::North => face("Y", tr!("Triangle", "Triângulo"), "X"),
        GamepadBtn::LeftShoulder => face("LB", "L1", "L"),
        GamepadBtn::RightShoulder => face("RB", "R1", "R"),
        GamepadBtn::Back => face("View", "Share", "-"),
        GamepadBtn::Start => face("Menu", "Options", "+"),
        GamepadBtn::LeftStick => "L3",
        GamepadBtn::RightStick => "R3",
        GamepadBtn::DPadUp => "↑",
        GamepadBtn::DPadDown => "↓",
        GamepadBtn::DPadLeft => "←",
        GamepadBtn::DPadRight => "→",
        other => return other.string(),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quick_tap_of_b_binds_it_on_release() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut h = BHold::default();
        assert_eq!(h.step(false, false, t0), BHoldAct::None);
        assert_eq!(h.step(true, true, t0), BHoldAct::Holding);
        assert_eq!(h.step(false, true, ms(300)), BHoldAct::Holding);
        assert_eq!(h.step(false, false, ms(400)), BHoldAct::Tap);
        assert_eq!(h.progress(t0), None);
    }

    #[test]
    fn holding_b_for_a_second_cancels() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut h = BHold::default();
        h.step(true, true, t0);
        assert!((h.progress(ms(500)).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(h.step(false, true, ms(999)), BHoldAct::Holding);
        assert_eq!(h.step(false, true, ms(1000)), BHoldAct::Cancel);
        // O B ainda segurado não vira outro toque ao soltar.
        assert_eq!(h.step(false, false, ms(1100)), BHoldAct::None);
    }

    #[test]
    fn every_button_is_on_the_screen_once() {
        for b in PadButton::ALL {
            assert_eq!(ORDER.iter().filter(|&&o| o == b).count(), 1);
        }
    }

    #[test]
    fn device_row_goes_around() {
        let mut s = ControlsScreen::new();
        s.adjust(false);
        assert_eq!(s.device, DEVICES - 1);
        s.adjust(true);
        assert_eq!(s.device, 0);
        s.sel = ROW_TEST;
        s.adjust(true);
        assert_eq!(s.device, 0, "só a linha do aparelho troca de aparelho");
    }
}
