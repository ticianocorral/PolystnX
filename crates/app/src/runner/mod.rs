//! The emulator run-loop, factored out of the `emu-run` binary so the unified
//! `polystnx` binary can call it between selector visits. Presentation is fixed:
//! RF NTSC + CRT-tube warp (see docs/fase-0.md).

use polystnx_platform::tr;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use polystnx_emulation::{
    AnalogStick, Button, Core, Frame as EmuFrame, PixelFormat as EmuFormat, MEMORY_SAVE_RAM,
};
use polystnx_platform::{
    Cabinet, CardEntry, CardSaveRow, CardsView, FrameRef, MenuNav, ModalBackdrop, Osk, OskOutcome,
    PanelButton, PixelFormat as PlatFormat, Platform, TextField, UiEvent, WindowButton, MAX_PORTS,
};

use crate::config::Config;

mod paths;
pub use self::paths::*;
mod cards;
use self::cards::*;
mod pace;
pub use self::pace::*;
mod cheats;
use self::cheats::*;
mod notes;

mod game_menu;
use self::notes::*;

/// How often to flush battery SRAM to disk while playing (frames ≈ 10 s).
/// Save-state slots, `0`..`9`.
const SLOTS: u8 = 10;
/// Max characters a pause-book free-text note may hold (plan revision) —
/// enforced live, as it's typed, not just on save.
const NOTE_CHAR_LIMIT: usize = 120;
/// The dim, near-still hiss the screen idles at once the console is off
/// (plan §3.3) — also what the next screen fades in from, and the idle/root
/// screen's resting level (`crate::idle`).
pub(crate) const OFF_STATIC_LEVEL: f32 = 0.12;

/// Why the run-loop returned.
pub enum GameExit {
    /// Ejected — the caller goes back to the shelf. Carries the signal-off static level the screen
    /// settled on, so the next screen can fade in over it instead of a fresh
    /// burst (plan §3.3, "a estante entra por cima").
    Ejected { static_level: f32 },
    /// Window close / Cmd-Q / headless self-check done — tear the app down.
    Quit,
}

/// Everything [`run_game`] needs for one session.
pub struct GameSpec {
    pub core: PathBuf,
    pub rom: PathBuf,
    pub system_dir: PathBuf,
    pub save_dir: PathBuf,
    /// Where per-game notebooks live: `<title>/01.png`..`15.png` for the
    /// photo slots, `<title>/01.txt`..`15.txt` for the text-note slots
    /// (both fixed at 15, plan revision — numbered independently of each
    /// other) (plan §3.4).
    pub notes_dir: PathBuf,
    /// Headless self-check: `(path, frame)` — run to `frame`, dump a BMP, exit.
    pub shot: Option<(PathBuf, u32)>,
    /// Local logo art (`assets/logo/<rom>.*`) for the top of the side panel.
    /// `None` shows the ROM's name instead (plan §3.2, item 1).
    pub logo: Option<PathBuf>,
    /// O memory card físico encaixado no slot 1 (`memcards/<nome>.mcr`,
    /// biblioteca compartilhada do plano §3). Quando presente, ele É o save:
    /// o conteúdo entra no `SAVE_RAM` ao inserir o disco e o flush periódico
    /// volta para o card — nunca para uma pasta do jogo. `None` = slot vazio
    /// (o jogo avisa "no memory card" sozinho). Os lançamentos do app passam
    /// SEMPRE `None` — encaixar card é manual, pelo modal de cards; o
    /// auto-encaixe era o mecanismo do apagão de saves.
    pub card1: Option<PathBuf>,
    /// O nome canônico (No-Intro, do DAT) para o TOPO DO PAINEL. Os arquivos
    /// de save/nota/cheat continuam chaveados pelo nome do arquivo do jogo —
    /// trocar o nome canônico nunca orfana um save.
    pub display_title: Option<String>,
    /// Local cartridge art (`assets/cartridge/<rom>.*`), shown in the panel
    /// alongside the logo when present (plan revision) — `None` just skips
    /// that block, no fallback needed.
    pub cartridge: Option<PathBuf>,
    /// Headless self-check: skip straight to the console-off signal-off snow
    /// and save `shot` there, instead of running the game to `shot`'s frame
    /// count.
    pub shot_off: bool,
    /// Headless self-check: force one `NoteCapture` at `shot`'s frame (or
    /// frame 1 without one), exactly like clicking "Nota" live — so `--shot`
    /// can prove out the panel's notebook block without a window.
    pub debug_note_capture: bool,
    /// Headless self-check: skip straight to the pause book (plan §3.2/§3.4)
    /// instead of gameplay, so `--shot` can prove it out against whatever
    /// notes already exist on disk for this ROM.
    pub debug_shot_pause: bool,
    /// Headless self-check: skip straight to one of the save/load-state or
    /// print slot pickers (plan revision) instead of gameplay — `"save"`,
    /// `"load"`, or `"print"`; anything else is ignored (no modal shown).
    pub debug_shot_modal: Option<String>,
    /// Dev/testing: `Some(dir)` salva frames da animação de inserção do
    /// cartucho em `dir` (o gif do site é gerado com isto) e sai, sem
    /// live loop.
    pub debug_cart_anim: Option<std::path::PathBuf>,
}

const PAD: [(Button, polystnx_platform::PadButton); 14] = {
    use polystnx_platform::PadButton as P;
    [
        (Button::B, P::B),
        (Button::Y, P::Y),
        (Button::Select, P::Select),
        (Button::Start, P::Start),
        (Button::Up, P::Up),
        (Button::Down, P::Down),
        (Button::Left, P::Left),
        (Button::Right, P::Right),
        (Button::A, P::A),
        (Button::X, P::X),
        (Button::L, P::L),
        (Button::R, P::R),
        (Button::L2, P::L2),
        (Button::R2, P::R2),
    ]
};

/// Snapshot de entrada de um tick — o `Input` da plataforma não é Send.
#[derive(Default)]
struct PadSnapshot {
    buttons: Vec<(usize, Button, bool)>,
    analog: Vec<(usize, i16, i16, i16, i16)>,
}

enum CoreCmd {
    Run {
        input: PadSnapshot,
    },
    /// Snapshot do SAVE_RAM (o card do slot 1 vivo no core) — troca quente
    /// salva o card que sai ANTES de mexer na memória, e o flush periódico
    /// banker os saves contra crash.
    Sram {
        tx: std::sync::mpsc::Sender<Option<Vec<u8>>>,
    },
    Reset,
    /// O botão ANALOG: liga/desliga o DualShock (analógico + vibração) na
    /// porta 1 do core.
    AnalogMode {
        on: bool,
    },
    CheatReset,
    CheatSet {
        i: u32,
        on: bool,
        code: String,
    },
    SaveState {
        tx: std::sync::mpsc::Sender<Vec<u8>>,
    },
    LoadState {
        bytes: Vec<u8>,
    },

    WriteMem {
        id: u32,
        bytes: Vec<u8>,
    },
    /// Troca de card com o console LIGADO (plan revision: "inserir, remover
    /// e trocar de slot ... deve refletir no game ou na bios"): salva o
    /// estado, recria o core com o card novo injetado pós-load (o único
    /// seed que gruda — o WriteMem em sessão é sobrescrito pelo core) e
    /// retoma do estado. O savestate NÃO carrega memcards (provado em
    /// probe), então o card novo sobrevive à retomada.
    ReseedCards {
        core_path: PathBuf,
        disc: PathBuf,
        bios_dir: PathBuf,
        save_dir: PathBuf,
        /// Conteúdo do card do slot 1: `Some(bytes)` injeta o card;
        /// `Some(zeros)` = slot vazio (o core formatará no primeiro acesso).
        card1: Option<Vec<u8>>,
        /// A sessão de BIOS roda com a bandeja aberta (boot ejetado) — o
        /// core novo precisa reabri-la, senão o disco carrega por cima da
        /// BIOS na retomada.
        eject_tray: bool,
        /// O botão ANALOG estava ligado: o core novo nasce digital e precisa
        /// do DualShock de volta.
        analog: bool,
        tx: std::sync::mpsc::Sender<bool>,
    },
    /// Sem disco + Reset: reseta e boota a BIOS (o console fica ligado).
    /// Abre (`true`)/fecha (`false`) a BANDEJA pela disk control interface —
    /// o jogo emulado VÊ a tampa abrir (telas de erro reais dele).
    TrayEject {
        ejected: bool,
    },
}

/// O que um `Run` produz: frame, aspecto, áudio do quadro.
struct CoreOut {
    frame: Option<EmuFrame>,
    aspect: f32,
    audio: Vec<i16>,
}

/// Core bruto (handles de dlopen) atravessando uma fronteira de thread.
struct CoreRunning(Option<Core>);
unsafe impl Send for CoreRunning {}
fn spawn_core_worker(
    core: Core,
) -> (
    std::sync::mpsc::Sender<CoreCmd>,
    std::sync::mpsc::Receiver<CoreOut>,
    std::thread::JoinHandle<()>,
) {
    let (tx, rx) = std::sync::mpsc::channel::<CoreCmd>();
    let (otx, orx) = std::sync::mpsc::channel::<CoreOut>();
    let handle = std::thread::Builder::new()
        .name("core-psx".into())
        .spawn(move || {
            // Prioridade baixa para a thread do core (macOS: nice afeta só a
            // thread): nas FMVs o software renderer satura as CPUs e a thread
            // de UI (bomba de eventos do SDL) era preterida — a "travada".
            #[cfg(target_os = "macos")]
            unsafe {
                libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, 12);
            }
            let mut running = CoreRunning(Some(core));
            while let Ok(cmd) = rx.recv() {
                // None só DENTRO do ReseedCards (a lib descarrega entre um core
                // e outro — dlopen refcounted); fora dele, sempre Some.
                let Some(core) = running.0.as_mut() else {
                    break; // core morto (falha de recriação): a sessão acaba
                };
                match cmd {
                    CoreCmd::Run { input } => {
                        for (port, btn, held) in &input.buttons {
                            core.set_button(*port, *btn, *held);
                        }
                        for (port, lx, ly, rx_, ry_) in &input.analog {
                            core.set_analog(*port, AnalogStick::Left, *lx, *ly);
                            core.set_analog(*port, AnalogStick::Right, *rx_, *ry_);
                        }
                        core.run();
                        let audio = core.audio().to_vec();
                        let aspect = core.av_info().aspect_ratio;
                        let frame = core.take_frame();
                        let _ = otx.send(CoreOut {
                            frame,
                            aspect,
                            audio,
                        });
                    }
                    CoreCmd::Sram { tx } => {
                        let _ = tx.send(core.sram());
                    }
                    CoreCmd::Reset => core.reset(),
                    CoreCmd::AnalogMode { on } => {
                        for port in 0..MAX_PORTS as u32 {
                            core.set_analog_mode(port, on);
                        }
                    }
                    CoreCmd::TrayEject { ejected } => {
                        if core.set_eject_state(ejected).is_none() {
                            log::warn!("worker: core sem disk control interface");
                        }
                    }
                    CoreCmd::CheatReset => core.cheat_reset(),
                    CoreCmd::CheatSet { i, on, code } => {
                        core.cheat_set(i, on, &code);
                    }
                    CoreCmd::SaveState { tx } => {
                        let _ = tx.send(core.save_state().unwrap_or_default());
                    }
                    CoreCmd::LoadState { bytes } => {
                        core.load_state(&bytes);
                    }
                    CoreCmd::WriteMem { id, bytes } => {
                        core.write_memory(id, &bytes);
                    }
                    CoreCmd::ReseedCards {
                        core_path,
                        disc: reseed_disc,
                        bios_dir,
                        save_dir,
                        card1,
                        eject_tray,
                        analog,
                        tx,
                    } => {
                        // A troca ao vivo: state → core novo (o card entra no
                        // boot via WriteMem — em sessão o core sobrescreve
                        // qualquer WriteMem) → load_state. O savestate não
                        // carrega memcards (probe), então o card novo fica.
                        let state = core.save_state();
                        let old = running.0.take();
                        drop(old);
                        match (Core::load(&core_path), state) {
                            (Ok(mut fresh), Some(state)) => {
                                fresh.set_directories(&bios_dir, &save_dir);
                                fresh.set_variable("pcsx_rearmed_memcard2", "enabled");
                                fresh.set_variable("pcsx_rearmed_nocdaudio", "disabled");
                                fresh.init();
                                if fresh.load_game(&reseed_disc, &[]).is_ok() {
                                    for port in 0..MAX_PORTS as u32 {
                                        fresh.set_analog_mode(port, analog);
                                    }
                                    if let Some(bytes) = &card1 {
                                        fresh.write_memory(MEMORY_SAVE_RAM, bytes);
                                    }
                                    if fresh.load_state(&state) {
                                        // A bandeja REABRE DEPOIS do load_state:
                                        // a retomada restaura a unidade de CD
                                        // fechada, e a BIOS — ao voltar ao menu
                                        // principal — via disco + tampa fechada
                                        // e INICIAVA O JOGO SOZINHA (sem ninguém
                                        // fechar a tampa). Reabrindo aqui, o
                                        // shell continua no menu com a tampa
                                        // aberta, como o console real.
                                        if eject_tray && fresh.set_eject_state(true).is_none() {
                                            log::warn!(
                                                "card: core sem disk control — bandeja não reaberta"
                                            );
                                        }
                                        log::info!(
                                            "card: troca ao vivo aplicada ({})",
                                            if card1.is_some() {
                                                "card encaixado"
                                            } else {
                                                tr!("empty slot", "slot vazio")
                                            }
                                        );
                                        running.0 = Some(fresh);
                                        let _ = tx.send(true);
                                    } else {
                                        log::warn!("card: load_state recusado — a sessão acaba");
                                        let _ = tx.send(false);
                                    }
                                } else {
                                    log::warn!(
                                        "card: load do disco falhou no reseed — a sessão acaba"
                                    );
                                    let _ = tx.send(false);
                                }
                            }
                            (Err(e), _) => {
                                log::warn!("card: recriando o core: {e} — a sessão acaba");
                                let _ = tx.send(false);
                            }
                            (_, None) => {
                                log::warn!("card: sem savestate para retomar — a sessão acaba");
                                let _ = tx.send(false);
                            }
                        }
                    }
                }
            }
        })
        .expect("thread do core");
    (tx, orx, handle)
}

/// How long a silent action's button shows "feito!" after firing (plan
/// revision, fixing a real report: clicking Nota gave zero on-screen
/// feedback, so a player clicked it seven times thinking nothing happened —
/// it had, every time). Long enough to register as intentional, short
/// enough to not look stuck.
const FLASH_DURATION: Duration = Duration::from_millis(900);

/// Grade de luma amostrada do quadro XRGB8888 (48×36) — o "igual?" barato
/// entre quadros reais consecutivos. A tela PARADA é a assinatura do freeze
/// de loading do PS1: o Rearmed é leve e segue entregando 60 fps com o jogo
/// preso no CD, então o ritmo dos quadros não revela leitura nenhuma.
fn luma_grid(pixels: &[u8], width: u32, height: u32, out: &mut Vec<u8>) {
    const COLS: usize = 48;
    const ROWS: usize = 36;
    out.clear();
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return;
    }
    for r in 0..ROWS {
        let y = (r * h / ROWS).min(h - 1);
        let row = &pixels[y * w * 4..(y * w + w) * 4];
        for c in 0..COLS {
            let x = (c * w / COLS).min(w - 1);
            let p = &row[x * 4..x * 4 + 4];
            out.push(
                ((u32::from(p[0]) * 299 + u32::from(p[1]) * 587 + u32::from(p[2]) * 114) / 1000)
                    as u8,
            );
        }
    }
}

/// O SPU calado no quadro (pico abaixo do ruído de 8 bits): na leitura o
/// jogo solta o CD e a música em stream (XA/CDDA) para antes da tela voltar.
fn audio_mudo(samples: &[i16]) -> bool {
    samples.iter().all(|&s| s.abs() < 512)
}

/// Whether `b`'s flash is still showing — `flash` maps a button to when it
/// last fired, only ever holding entries for buttons that flash at all.
fn flashed(flash: &HashMap<PanelButton, Instant>, b: PanelButton) -> bool {
    flash.get(&b).is_some_and(|t| t.elapsed() < FLASH_DURATION)
}

/// How long Reset's rocker stays "up" after a click before springing back
/// down on its own (plan revision — a momentary switch, not a toggle like
/// Power's). Shorter than `FLASH_DURATION`: a real spring-back reads as
/// snappy, not as a held state to notice.
const RESET_SPRING: Duration = Duration::from_millis(220);

/// How long the "CH 3" channel banner stays over the picture after power-on
/// (plan revision: "quando ligar o console, mostrar por 3 segundos e remover
/// da tela"). While the console is off, the static path draws it constantly
/// instead — see `Cabinet::present_static`.
const CH3_FLASH: Duration = Duration::from_secs(3);

/// Whether Reset's rocker should be drawn up right now — same `flash` map
/// the "feito!" labels use, just a different (shorter) window.
fn reset_pressed(flash: &HashMap<PanelButton, Instant>) -> bool {
    flash
        .get(&PanelButton::Reset)
        .is_some_and(|t| t.elapsed() < RESET_SPRING)
}

/// The side panel's command legend (plan §3.2, item 3; plan revision:
/// mouse/gamepad only, so labels don't carry a key name any more) — some
/// live-refreshed every frame via `Cabinet::set_commands` since their text
/// depends on state (`flash`), not just the console being on. Power/Eject/
/// Reset aren't in here: they're drawn as their own rocker-switch widgets
/// straight off `panel.powered`/`panel.reset_pressed` (see `draw_panel`/
/// `draw_rocker`). Salvar/Carregar/Printscreen no longer carry a slot
/// number in their label (plan revision — confusing next to the old
/// cyclers): clicking any of the three now opens a modal to pick one, so
/// the label just names the action. Cheats are no longer here: they are
/// chosen in the Cheater Fish, before the game. Games are
/// only ever picked from the shelf (plan revision: the in-panel
/// insert/eject/m3u commands are gone), so there's nothing disc-shaped
/// left to list here.
fn command_rows(flash: &HashMap<PanelButton, Instant>) -> Vec<(PanelButton, String, bool)> {
    [
        (PanelButton::Notebook, tr!("Notes", "Notas")),
        (PanelButton::PrintScreen, tr!("Shot", "Print")),
        (PanelButton::SaveState, tr!("Save", "Salvar")),
        (PanelButton::LoadState, tr!("Load", "Carregar")),
    ]
    .into_iter()
    .map(|(b, name)| {
        let label = if flashed(flash, b) {
            tr!("Done!", "Feito!")
        } else {
            name
        };
        (b, label.to_string(), true)
    })
    .collect()
}

/// Um botão do controle com um diálogo aberto → o evento do clique que ele
/// substitui (mover o destaque age direto no gabinete).
fn modal_pad_event(
    cab: &mut Cabinet,
    modal: Modal,
    cards: &CardsScreen,
    nav: MenuNav,
) -> Option<UiEvent> {
    if modal == Modal::Cards {
        return match nav {
            MenuNav::Up => Some(UiEvent::ModalScrollUp),
            MenuNav::Down => Some(UiEvent::ModalScrollDown),
            MenuNav::Back => Some(UiEvent::ModalCancel),
            // Apagar é só com o clique: A nunca confirma.
            MenuNav::Confirm if !cards.confirm_delete => Some(UiEvent::CardUse),
            _ => None,
        };
    }
    match nav {
        MenuNav::Up => cab.move_modal_cursor(0, -1),
        MenuNav::Down => cab.move_modal_cursor(0, 1),
        MenuNav::Left => cab.move_modal_cursor(-1, 0),
        MenuNav::Right => cab.move_modal_cursor(1, 0),
        MenuNav::Back => return Some(UiEvent::ModalCancel),
        MenuNav::Confirm => match cab.modal_cursor() {
            Some(i) => return Some(UiEvent::ModalPick(i as u16)),
            // O primeiro toque só acende o destaque.
            None => cab.move_modal_cursor(0, 1),
        },
        _ => {}
    }
    None
}

/// O mesmo, no caderno: LB/RB folheiam as anotações, os lados os prints.
fn book_pad_event(nav: MenuNav) -> Option<UiEvent> {
    match nav {
        MenuNav::PageUp => Some(UiEvent::TextPrev),
        MenuNav::PageDown => Some(UiEvent::TextNext),
        MenuNav::Left => Some(UiEvent::NotePrev),
        MenuNav::Right => Some(UiEvent::NoteNext),
        MenuNav::Back => Some(UiEvent::TogglePause),
        _ => None,
    }
}

/// Write battery SRAM to `path` if it changed since the last flush.
/// Desligar (plan §3.3): a short burst of RF snow through the tube with a
/// decaying buzz, settling to a dim near-still hiss — never a full-screen
/// flash, and the noise cuts rather than lingers.
fn power_off_burst(plat: &Platform, cab: &mut Cabinet) -> f32 {
    const RATE: u32 = 22_050;
    const SPAN: Duration = Duration::from_millis(650);
    // The real power-switch foley replaces the synthesized buzz (plan
    // revision); the visual burst plays either way.
    let has_sfx = crate::sfx::play(cab, crate::sfx::Sfx::PowerOff);
    let audio = (!has_sfx).then(|| plat.open_audio(RATE).ok()).flatten();
    let frame = UI_FRAME;
    let mut rng: u32 = 0x1234_5678;
    let start = Instant::now();

    while start.elapsed() < SPAN {
        let t = (start.elapsed().as_secs_f32() / SPAN.as_secs_f32()).min(1.0);
        // Entrada composta: a imagem colapsa para o preto e assenta no azul
        // escuro de repouso — sem flash (o brilho era ficção de RF).
        let level = OFF_STATIC_LEVEL * (1.0 - t);
        cab.present_static(level);

        if let Some(a) = &audio {
            let n = (RATE / 60) as usize;
            let amp = ((1.0 - t) * 8000.0) as i32;
            let mut buf = Vec::with_capacity(n * 2);
            for _ in 0..n {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let s = (((rng >> 8) & 0xFFFF) as i32 - 0x8000) * amp / 0x8000;
                let v = s.clamp(-32000, 32000) as i16;
                buf.push(v);
                buf.push(v);
            }
            a.queue(&buf);
        }
        std::thread::sleep(frame);
    }
    if let Some(a) = &audio {
        a.clear(); // buzz cut, not fade-out tail
    }
    OFF_STATIC_LEVEL
}

/// Ligar de novo: the mirror of `power_off_burst` — snow clears from a dim
/// hiss back up to a brief bright burst, then cuts to the game resuming
/// exactly where it was paused.
fn power_on_burst(plat: &Platform, cab: &mut Cabinet) {
    const RATE: u32 = 22_050;
    const SPAN: Duration = Duration::from_millis(120);
    let has_sfx = crate::sfx::play(cab, crate::sfx::Sfx::PowerOn);
    let audio = (!has_sfx).then(|| plat.open_audio(RATE).ok()).flatten();
    let frame = UI_FRAME;
    let mut rng: u32 = 0x8765_4321;
    let start = Instant::now();

    while start.elapsed() < SPAN {
        let t = (start.elapsed().as_secs_f32() / SPAN.as_secs_f32()).min(1.0);
        // Ligar na entrada composta: o brilho CAI para o preto e o quadro do
        // jogo chega em seguida — a TV "trocando de entrada".
        let level = OFF_STATIC_LEVEL * (1.0 - t);
        cab.present_static(level);

        if let Some(a) = &audio {
            let n = (RATE / 60) as usize;
            let amp = (t * 8000.0) as i32;
            let mut buf = Vec::with_capacity(n * 2);
            for _ in 0..n {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                let s = (((rng >> 8) & 0xFFFF) as i32 - 0x8000) * amp / 0x8000;
                let v = s.clamp(-32000, 32000) as i16;
                buf.push(v);
                buf.push(v);
            }
            a.queue(&buf);
        }
        std::thread::sleep(frame);
    }
    if let Some(a) = &audio {
        a.clear();
    }
}

/// The session clock's live value (plan revision: "considerar o tempo que o
/// jogo esta rodando, com o power ligado") — `elapsed` is what's already
/// banked from earlier power-on stretches this session, `since` is when the
/// current one began (`None` while powered off, in which case the clock is
/// just frozen at `elapsed`).
fn live_session_time(elapsed: Duration, since: Option<Instant>) -> Duration {
    elapsed + since.map(|t| t.elapsed()).unwrap_or_default()
}

/// The cartridge sliding into the console's slot (plan revision: "a animação
/// deveria estar onde está o cartucho durante a gameplay, não uma
/// transição") — played in the panel's own cartridge block (`Cabinet::
/// set_cartridge_motion` driving `draw_panel_slot`), right where the
/// cartridge lives for the rest of the session: the game's art drops into
/// the slot's dark mouth with a smoothstep ease until it seats, over the
/// signal-off CRT. Silenciosa de propósito (plan revision: "remover som ao
/// encaixar e remover o disco") — o movimento é o próprio feedback. A no-op
/// with no cartridge art to animate — the slot would sit empty. Skipped for
/// a headless `--shot` capture by the caller (`spec.shot.is_none()`, same
/// reasoning `power_on_burst`/`power_off_burst` don't need — there's no
/// button to click there, so this has no live trigger to skip in the first
/// place; the guard is really about the "plain `--shot`" mode that still
/// runs the live loop for a few frames).
fn cartridge_insert_animation(cab: &mut Cabinet) {
    const SPAN: Duration = Duration::from_millis(520);
    let frame = UI_FRAME;
    let start = Instant::now();

    while start.elapsed() < SPAN {
        let t = (start.elapsed().as_secs_f32() / SPAN.as_secs_f32()).min(1.0);
        cab.set_cartridge_motion(Some((t, false)));
        // Só estática — a estante NÃO volta no meio da animação (era o
        // "pisca": estática -> estante -> estática em meio segundo).
        cab.present_static(OFF_STATIC_LEVEL);
        std::thread::sleep(frame);
    }
    cab.set_cartridge_motion(None);
    cab.present_static(OFF_STATIC_LEVEL);
}

/// The mirror of `cartridge_insert_animation`, played right as an
/// already-off cartridge actually leaves (`UiEvent::Eject`'s second branch,
/// plan revision: "criar animacao de... ejetar cartucho") — the same panel
/// slot in reverse: the cartridge pops up out of the mouth and rises clear
/// of the block, easing out as it goes. Silenciosa de propósito (plan
/// revision: "remover som ao encaixar e remover o disco"). Also a no-op
/// with no cartridge art. `cab.clear_panel()` on the way to the idle screen
/// right after drops the panel entirely, so there's no stuck mid-motion
/// state left over to reset here.
fn cartridge_eject_animation(cab: &mut Cabinet) {
    const SPAN: Duration = Duration::from_millis(430);
    let frame = UI_FRAME;
    let start = Instant::now();

    while start.elapsed() < SPAN {
        let t = (start.elapsed().as_secs_f32() / SPAN.as_secs_f32()).min(1.0);
        cab.set_cartridge_motion(Some((t, true)));
        cab.present_static(OFF_STATIC_LEVEL);
        std::thread::sleep(frame);
    }
}

/// Decode scraped art (panel logo, note thumbnail, …) small enough for its
/// slot, keeping alpha for transparent logos.
fn decode_art(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>)> {
    let img = crate::imgutil::open_limited(path, crate::imgutil::ART_MAX_SIDE)?
        .thumbnail(max, max)
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw()))
}

/// Decode a core frame's raw pixels into plain RGB8 — the un-warped, un-NTSC'd
/// picture, not what's on screen, so a captured password stays legible on the
/// page (plan §3.4: "é como se fazia no papel").
fn frame_to_rgb8(frame: &EmuFrame) -> image::RgbImage {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut img = image::RgbImage::new(frame.width, frame.height);
    for y in 0..h {
        let row = &frame.pixels[y * frame.pitch..];
        for x in 0..w {
            let rgb = match frame.format {
                EmuFormat::Rgb565 => {
                    let px = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                    let (r5, g6, b5) = ((px >> 11) & 0x1F, (px >> 5) & 0x3F, px & 0x1F);
                    [
                        ((r5 << 3) | (r5 >> 2)) as u8,
                        ((g6 << 2) | (g6 >> 4)) as u8,
                        ((b5 << 3) | (b5 >> 2)) as u8,
                    ]
                }
                EmuFormat::Rgb1555 => {
                    let px = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                    let (r5, g5, b5) = ((px >> 10) & 0x1F, (px >> 5) & 0x1F, px & 0x1F);
                    [
                        ((r5 << 3) | (r5 >> 2)) as u8,
                        ((g5 << 3) | (g5 >> 2)) as u8,
                        ((b5 << 3) | (b5 >> 2)) as u8,
                    ]
                }
                // XRGB8888, little-endian bytes: B, G, R, X.
                EmuFormat::Xrgb8888 => {
                    let o = x * 4;
                    [row[o + 2], row[o + 1], row[o]]
                }
            };
            img.put_pixel(x as u32, y as u32, image::Rgb(rgb));
        }
    }
    img
}

/// O campo de texto do jogo (anotação, nome do print, nome do card), com o
/// teclado na tela de quem está no controle.
struct Editor {
    field: TextField,
    osk: Osk,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            field: TextField::new("", 0, false),
            osk: Osk::new(),
        }
    }
}

impl Editor {
    fn open(&mut self, plat: &Platform, cab: &mut Cabinet, edit: NoteEdit, text: &str) {
        self.field = TextField::new(text, edit.limit(), false);
        self.osk.begin(plat.last_input_was_pad());
        self.show(cab, edit);
        plat.start_text_input(cab);
    }

    fn show(&self, cab: &mut Cabinet, edit: NoteEdit) {
        let (draft, limit) = (Some(self.field.text()), edit.limit());
        if edit.in_modal() {
            cab.set_modal_draft(draft, limit, edit.heading());
        } else {
            cab.set_pause_draft(draft, limit, edit.heading());
        }
        cab.set_osk(Some((&self.osk, &self.field, edit.heading())));
    }
}

/// O caminho do som do jogo até a caixa: o volume da TV e, se for o caso, o
/// alto-falante dela.
#[derive(Default)]
struct GameSound {
    buf: Vec<i16>,
    speaker: polystnx_platform::TvSpeaker,
}

impl GameSound {
    /// Enfileira o áudio de um quadro. TV desligada: nada toca e a fila é
    /// limpa, e ao religar o som volta no tempo do jogo.
    fn queue(&mut self, audio: &polystnx_platform::AudioOut, cab: &Cabinet, samples: &[i16]) {
        if !cab.tv_on() {
            audio.clear();
            return;
        }
        let vol = cab.volume().min(16) as i32;
        if vol == 0 {
            return; // mudo, nada entra na fila
        }
        let small = cab.tv_sound() == polystnx_platform::TvSound::Speaker;
        if vol == 16 && !small {
            audio.queue(samples);
            return;
        }
        self.buf.clear();
        self.buf
            .extend(samples.iter().map(|&s| (s as i32 * vol / 16) as i16));
        if small {
            self.speaker.process(&mut self.buf, audio.source_rate);
        }
        audio.queue(&self.buf);
    }
}

/// O que o core lê neste quadro: o teclado e o primeiro controle na entrada
/// 1, o segundo controle na 2. Com o ANALOG desligado os sticks ficam mudos.
fn pad_snapshot(input: &polystnx_platform::Input, mute: bool, analog: bool) -> PadSnapshot {
    let mut snap = PadSnapshot::default();
    for port in 0..MAX_PORTS {
        for (rb, pb) in PAD {
            snap.buttons.push((port, rb, !mute && input.held(port, pb)));
        }
        let stick = |n| {
            if analog {
                input.analog(port, n)
            } else {
                (0, 0)
            }
        };
        let ((lx, ly), (rx, ry)) = (stick(0), stick(1));
        snap.analog.push((port, lx, ly, rx, ry));
    }
    snap
}

/// Load the core + ROM and run until the player leaves, drawing into `cab` (the
/// one persistent window). `plat` and `cab` both outlive the call so `polystnx`
/// can reuse them for the next screen.
/// Guarda o quadro no buffer reutilizado do `last_frame` (565 converte
/// para XRGB8888; 888 copia como veio).
fn store_into(frame: &EmuFrame, buf: &mut Vec<u8>) {
    buf.clear();
    if frame.format == EmuFormat::Rgb565 {
        buf.reserve(frame.width as usize * frame.height as usize * 4);
        for chunk in frame.pixels.as_chunks::<2>().0 {
            let v = u16::from_le_bytes([chunk[0], chunk[1]]);
            let r = (((v >> 11) & 0x1f) * 255 / 31) as u8;
            let g = (((v >> 5) & 0x3f) * 255 / 63) as u8;
            let b = ((v & 0x1f) * 255 / 31) as u8;
            buf.extend_from_slice(&[b, g, r, 255]);
        }
    } else {
        buf.extend_from_slice(&frame.pixels);
    }
}

pub fn run_game(
    plat: &mut Platform,
    cab: &mut Cabinet,
    spec: &GameSpec,
    cfg: &mut Config,
) -> Result<GameExit> {
    // --- load + identify -------------------------------------------------
    // IGUAL AO SNES: nada é apresentado aqui — a tela atual (a estante ou
    // a tela inicial) fica CONGELADA durante o carregar do core/disco
    // (1-2s). Trocar para estática no clique, e voltar a estante no meio
    // da animação, era o que fazia a tela "piscar" / parecer uma nova
    // tela por cima.
    cab.set_powered(false);
    let mut core =
        Core::load(&spec.core).with_context(|| format!("loading core {}", spec.core.display()))?;
    log::info!("core: {} {}", core.system_name(), core.system_version());
    core.set_directories(&spec.system_dir, &spec.save_dir);
    // Opções do core ANTES do retro_init: a declaração de opções do core
    // (SET_VARIABLES, disparada no init) ZERA a tabela e repõe defaults —
    // valores setados depois do init morriam nessa reposição (era o
    // "boot não aparece").
    // O PCSX Rearmed renderiza por software nativamente — o pipeline do app
    // é 2D (framebuffer → tubo), nada de contexto de GPU.
    // O card do SLOT 2 não é exposto pelo protocolo (só o id 0 existe) —
    // ligamos o segundo card do core e sincronizamos por arquivo.
    // Console de verdade: a intro do logo do PlayStation TOCA ao ligar (o
    // Rearmed vem com ela desligada) e o áudio de CD-DA fica ligado (o
    // Rearmed vem com `nocdaudio` ligado).
    core.set_variable("pcsx_rearmed_memcard2", "enabled");
    core.set_variable("pcsx_rearmed_show_bios_bootlogo", "enabled");
    core.set_variable("pcsx_rearmed_nocdaudio", "disabled");
    core.init();
    // A ponta de injeção: o card escolhido para o slot 2 é copiado para o
    // arquivo do core ANTES do load (o core o carrega no boot do jogo). Os
    // arquivos de trabalho do core moram na pasta memcards (plan revision:
    // "sempre usar a pasta memcards" — nada de card na pasta de saves).

    // Identidade do disco para o log — o serial lido de dentro do CHD
    // (a chave da estante; o core recebe o caminho, disco é need_fullpath).
    match polystnx_domain::DiscId::from_path(&spec.rom) {
        Ok(id) => log::info!("disco: {} ({} disco/s)", id.serial, id.discs),
        Err(e) => log::warn!("disco: {e}"),
    }

    // Discos não cabem em RAM: o core recebe o caminho (need_fullpath) e
    // lê o CHD por conta própria.
    // Per-game persistence — one folder per game, named for the title like
    // notes already are (plan revision — used to be a flat file per kind,
    // keyed by ROM hash: unreadable next to a folder a player might actually
    // open, and the hash bought rename-proofing nobody asked for here).
    let title = rom_title(&spec.rom);
    fs::create_dir_all(game_dir(&spec.save_dir, &title)).ok();
    // O save mora no card físico quando há um card no slot 1 (plano §3) —
    // insert, flush e tudo mais passam a apontar para o arquivo do card.
    // Mutável: a biblioteca de cards troca o encaixado com o console off.
    let mut current_card = spec.card1.clone();

    // Modo Libretro de memcard: o card do slot 1 entra pela MEMÓRIA —
    // WriteMem no SAVE_RAM logo após o load e antes do primeiro frame é o
    // único seed que gruda (probe: em sessão o core sobrescreve qualquer
    // WriteMem; o arquivo pcsx-card1.mcd é ignorado pelo core). A
    // persistência é do frontend: SRAM → card encaixado no flush/saída.
    // Card 2: o Rearmed não o expõe (id 1 = RTC) — só seed de arquivo no
    // boot, valendo a partir do próximo.
    let mut card_seed: Option<Vec<u8>> = None;
    if let Some(card1) = &spec.card1 {
        match std::fs::read(card1) {
            Ok(bytes) if bytes.len() == crate::memcard::CARD_SIZE => {
                card_seed = Some(bytes);
            }
            // Card que existe mas não serve: o slot fica vazio E desencaixado
            // — senão o flush gravaria a SRAM da sessão por cima dele.
            Ok(_) => {
                log::warn!("card 1: {} não tem 128 KB — slot vazio", card1.display());
                current_card = None;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                log::info!(
                    "card 1: {} ainda não existe — o core formata",
                    card1.display()
                );
            }
            Err(e) => {
                log::warn!("card 1: lendo {}: {e} — slot vazio", card1.display());
                current_card = None;
            }
        }
    } else {
        log::info!("card 1: slot vazio — sem card pra salvar");
    }

    // Um `.poly` abre direto; só os de vários discos passam pelo cache.
    let disc_path = crate::poly::playable(&spec.rom, &crate::dirs::disc_cache_dir())
        .with_context(|| format!("abrindo {}", spec.rom.display()))?;
    core.load_game(&disc_path, &[])
        .context("core rejected the disc")?;
    if let Some(bytes) = &card_seed {
        core.write_memory(MEMORY_SAVE_RAM, bytes);
        log::info!("card 1: encaixado no core ({} bytes)", bytes.len());
    }
    // Painel: o nome canônico do DAT quando há — os arquivos continuam
    // chaveados pelo stem.
    let panel_title = spec.display_title.clone().unwrap_or_else(|| title.clone());
    // Note slot (fixed 1..=15, not save-state's 0..=9) — which of the 15
    // the notebook's right page shows; Prev/Next move it while paused
    // there, and picking a print's destination in the Printscreen modal
    // moves it too, so the notebook opens on whatever was captured last.
    let mut note_slot: u8 = 1;
    // Text-note slot (plan revision) — same idea as `note_slot`, but for
    // the left page's 15 text notes; the two cursors are independent, so
    // paging through prints never moves which text slot is shown, or the
    // other way around.
    let mut text_slot: u8 = 1;

    // Sem filtro composto no PSX (plano §2): o frame do core vai direto
    // para a tubo; o filtro do blargg é do irmão de SNES.

    let av = core.av_info();
    log::info!(
        "av: {}x{} (max {}x{}) aspect={:.3} fps={:.3} sr={:.0}",
        av.base_width,
        av.base_height,
        av.max_width,
        av.max_height,
        av.aspect_ratio,
        av.fps,
        av.sample_rate
    );

    // Which note slots are pinned/captioned (plan revision) — loaded once,
    // mutated and re-saved in place on every pin toggle or rename.
    let mut notes_meta = load_notes_meta(&spec.notes_dir, &title);
    // One-time, no-op after the first run for this game — see the
    // function's own doc comment.
    migrate_legacy_text_notes(&spec.notes_dir, &title);

    // --- cheats: the full libretro-database slice for this title (plan
    // §4.4, revision) --- Matched by the ROM's own title (same string
    // saves/notes are keyed by), not the cartridge header any more — see
    // `polystnx_domain::cheats`'s doc comment for why. Empty if nothing in
    // the database lines up with it. Loaded before the side panel below,
    // since its command legend needs to know whether to show the Cheats
    // button at all (plan revision).
    let cheat_defs = polystnx_domain::cheats_for_title(&title);
    let cheat_path = cheat_state_path(&spec.save_dir, &title);
    let mut cheat_state = load_cheat_state(&cheat_path, cheat_defs.len());
    if !cheat_defs.is_empty() {
        core.cheat_reset();
        for (i, (def, &on)) in cheat_defs.iter().zip(&cheat_state).enumerate() {
            core.cheat_set(i as u32, on, def.code);
        }
    }
    // --- side panel: logo, cartridge art, command legend, session timer
    // (plan §3.2) — cartridge art is new (plan revision): a second, optional
    // image alongside the logo, same local-file convention.
    // "Done!" flash for otherwise-silent actions (Nota/Salvar/Carregar) —
    // see `flashed`/`FLASH_DURATION`.
    let mut flash: HashMap<PanelButton, Instant> = HashMap::new();
    // The command legend's last drawn signature (a "(feito!)" flash active?
    // all print slots pinned?) — `None` forces the first frame to draw it.
    let mut prev_sig: Option<bool> = None;
    // Drive: a tampa translúcida (OPEN abre/fecha sem desligar). O disco
    // escolhido na estante assenta no drive e lá fica — não há remoção nem
    // troca quente (plan revision: jogo só entra pela estante).
    let mut lid_open = false;
    // Os controles trocados de entrada (o clássico do Metal Gear: clicar na
    // entrada do console passa o pad 1 para a porta 2). O ARRASTO: press
    // numa entrada "pega" o controle, o movimento destaca o alvo e o soltar
    // na outra entrada completa a troca.
    // O modo analógico de cada entrada (o LED vermelho do botão ANALOG):
    // desligado zera os sticks daquela porta para o core.
    // O botão ANALOG do DualShock: SEMPRE desligado ao iniciar o jogo
    // (LED vermelho, modo digital) — ligar habilita o analógico e a
    // vibração de uma vez (plan revision).
    let mut analog_on = [false];
    // O encaixe do memory card (plan revision — o cartucho do SNES em
    // versão card): o card desliza pra dentro (true) ou pra fora (false).
    let mut card_motion: Option<(Instant, bool)> = None;
    // A animação aguardando a volta da cena principal (o modal do seletor
    // cobre a TV — disparar nele era animar para ninguém).
    let mut card_anim_pending: Option<bool> = None;
    // Troca de card ao vivo (ReseedCards): o resultado aplica a reaplicação
    // de cheats — o core novo nasce sem eles.
    let mut pending_reseed: Option<std::sync::mpsc::Receiver<bool>> = None;
    let commands = command_rows(&flash);
    let decode_panel_art = |path: &Option<PathBuf>, kind: &str| {
        path.as_ref().and_then(|p| match decode_art(p, 640) {
            Ok(mut img) => {
                // A arte do disco (a "capa" do PSX) gira na face do console:
                // mascarada num círculo inscrito, os cantos do png ficam
                // transparentes e o giro nunca passa do próprio disco.
                if kind == "disco" {
                    let (w, h) = (img.0 as i32, img.1 as i32);
                    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
                    let r = w.min(h) as f32 / 2.0;
                    // Furo central de CD de verdade (Ø15mm num disco de
                    // Ø120mm = 12,5% do raio): por ele aparece a mesa do
                    // spindle, que gira com o MESMO ângulo do disco.
                    let hole = r * 0.125;
                    for y in 0..h {
                        for x in 0..w {
                            let dx = x as f32 + 0.5 - cx;
                            let dy = y as f32 + 0.5 - cy;
                            let d2 = dx * dx + dy * dy;
                            if d2 > r * r || d2 < hole * hole {
                                img.2[(y * w + x) as usize * 4 + 3] = 0;
                            }
                        }
                    }
                }
                Some(img)
            }
            Err(e) => {
                log::warn!("{kind} {}: {e}", p.display());
                None
            }
        })
    };
    let logo_img =
        decode_panel_art(&spec.logo, "logo").map(|(w, h, rgba)| crate::logo::prepare(w, h, rgba));
    // Console tag wordmark on the slot's base (plan revision) — reloaded per
    // game launch so a direct `emu-run` shows it too; the baked-in image is
    // the fallback (see `console_art`).
    crate::console_art::load_console_logo(cab);
    crate::console_art::load_cd_reader(cab);
    crate::console_art::load_cd_seat(cab);
    // Sem arte de disco, o console gira o CD genérico (prata, com o nome).
    let cartridge_img = decode_panel_art(&spec.cartridge, "disco")
        .or_else(|| Some(crate::generic_disc::generic_disc(&title)));
    let has_cartridge_art = cartridge_img.is_some();
    cab.set_panel(
        logo_img.as_ref().map(|(w, h, d)| (*w, *h, d.as_slice())),
        cartridge_img
            .as_ref()
            .map(|(w, h, d)| (*w, *h, d.as_slice())),
        &panel_title,
        &commands,
    );
    // O nome do card encaixado vai impresso no adesivo da porta.
    cab.set_card_labels(crate::memcard::card_name(current_card.as_deref()).as_deref());
    // `set_cheats` has to come *after* `set_panel` — `set_panel` replaces
    // the whole `PanelInfo` (fresh `cheats: Vec::new()` included), so
    // calling this first, as an earlier revision did when the cheats-
    // loading block moved up ahead of the panel block (for `command_rows`'
    // `has_cheats` flag), silently wiped out the count before it ever
    // reached the screen — a real bug, caught by testing the panel's
    // "N cheats ativados" line and finding it never showed up at all.
    cab.set_cheats(&cheat_rows(&cheat_defs, &cheat_state));
    cab.set_drive(lid_open, true);

    // --- notes: the notebook block, empty until the first capture (§3.4) --
    fs::create_dir_all(&spec.notes_dir).ok();
    refresh_notes(
        cab,
        &spec.notes_dir,
        &title,
        note_slot,
        text_slot,
        &notes_meta,
    );

    // Headless self-check: skip straight to the idle "console off" screen.
    if spec.shot_off {
        if let Some((path, _)) = &spec.shot {
            cab.capture_static_bmp(OFF_STATIC_LEVEL, path)
                .map_err(|e| anyhow!(e.to_string()))?;
            log::info!("wrote {} (idle-off preview)", path.display());
        }
        return Ok(GameExit::Quit);
    }

    // Headless self-check: skip straight to the pause book, against whatever
    // notes already exist on disk for this ROM (build them with a separate
    // --debug-note-capture run first).
    if spec.debug_shot_pause {
        if let Some((path, _)) = &spec.shot {
            cab.set_pause_note(&title, NOTE_SLOTS as usize);
            show_note_slot(cab, &spec.notes_dir, &title, note_slot, &notes_meta);
            show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
            cab.capture_pause_bmp(path)
                .map_err(|e| anyhow!(e.to_string()))?;
            log::info!("wrote {} (pause book preview)", path.display());
        }
        return Ok(GameExit::Quit);
    }

    // Headless self-check: skip straight to one of the modals (plan
    // revision) instead of gameplay — same "build the rows, capture" shape
    // as the pause book above, just picking which modal by name.
    if let Some(kind) = &spec.debug_shot_modal {
        if let Some((path, _)) = &spec.shot {
            match kind.as_str() {
                "save" => cab.set_modal(
                    tr!("Save state", "Salvar estado"),
                    &save_slot_rows(&spec.save_dir, &title),
                ),
                "load" => cab.set_modal(
                    tr!("Load state", "Carregar estado"),
                    &load_slot_rows(&spec.save_dir, &title),
                ),
                "print" => cab.set_modal(
                    tr!("Where to save the screenshot?", "Onde salvar o print?"),
                    &print_slot_rows(&spec.notes_dir, &title, &notes_meta),
                ),
                // Not a real step on its own (there's no row list once
                // naming starts) — previews the draft view `NoteEdit::
                // PrintName` switches to after a slot's picked.
                "print-name" => {
                    cab.set_modal(
                        tr!("Where to save the screenshot?", "Onde salvar o print?"),
                        &[],
                    );
                    cab.set_modal_draft(
                        Some(""),
                        NoteEdit::PrintName(1).limit(),
                        NoteEdit::PrintName(1).heading(),
                    );
                }
                other => {
                    log::warn!(
                        "--debug-shot-modal {other}: unknown, expected save/load/print/print-name"
                    )
                }
            }
            cab.capture_modal_bmp(path)
                .map_err(|e| anyhow!(e.to_string()))?;
            log::info!("wrote {} (modal preview: {kind})", path.display());
        }
        return Ok(GameExit::Quit);
    }

    // The cartridge visibly sliding into the console's slot (plan revision),
    // right as the console goes from "nothing loaded" to "off, waiting for
    // Ligar" — skipped for a `--shot` capture (dev/testing; no button was
    // clicked to trigger it in the first place) and with no cartridge art to
    // animate.
    if spec.shot.is_none() && has_cartridge_art {
        cartridge_insert_animation(cab);
    }
    if let Some(dir) = &spec.debug_cart_anim {
        std::fs::create_dir_all(dir).map_err(|e| anyhow!(e.to_string()))?;
        for (i, t) in [0.0f32, 0.12, 0.25, 0.4, 0.55, 0.7, 0.85, 1.0]
            .iter()
            .enumerate()
        {
            cab.set_cartridge_motion(Some((*t, false)));
            cab.capture_static_bmp(OFF_STATIC_LEVEL, &dir.join(format!("cart_{i:02}.bmp")))
                .map_err(|e| anyhow!(e.to_string()))?;
        }
        cab.set_cartridge_motion(None);
        cab.capture_static_bmp(OFF_STATIC_LEVEL, &dir.join("cart_08.bmp"))
            .map_err(|e| anyhow!(e.to_string()))?;
        return Ok(GameExit::Quit);
    }

    // --- audio -----------------------------------------------------------
    // Sem dispositivo de áudio o jogo roda mudo em vez de não abrir.
    let audio_rate = av.sample_rate.round().max(8000.0) as u32;
    let audio = plat.open_audio(audio_rate).unwrap_or_else(|e| {
        log::warn!("áudio do jogo não abriu, seguindo mudo: {e}");
        polystnx_platform::AudioOut::muted(audio_rate)
    });
    let mut input = plat.new_input();

    let mut paused = false;
    let frame_time = Duration::from_secs_f64(1.0 / av.fps.max(1.0));
    let mut next = Instant::now();
    // Bússola do loop: a cada 10 s, qual ramo o tick está servindo (jogo,
    // pausa, modal, console off) e o in_flight. O travamento do macOS deixou
    // a main thread viva no pace_frame com o core parado no recv — ou seja,
    // o loop saiu do ramo de jogo sem ninguém saber por qual porta. Esta
    // linha nomeia o ramo no log, qualquer que seja ele.
    let mut estado_next = Instant::now();
    let mut frames: u32 = 0;
    let mut last_dims: Option<(u32, u32)> = None;
    // Don't let the audio queue run more than ~0.15 s ahead (latency creep).
    let audio_cap = (av.sample_rate / 6.0) as usize;
    let mut sound = GameSound::default();
    // Vigia da câmera lenta: o jogo corre à velocidade do tick da UI (um
    // Run do core por tick) — se o core entregar menos de ~55 quadros/s por
    // 3 s seguidos (fora do boot e das janelas furadas por pausa/modal),
    // o jogo está em câmera lenta e o usuário PRECISA ver isso: OSD no chin
    // + WARN no log com o nome do renderer ativo, no máximo uma vez por
    // minuto. `audio_dropped` conta os quadros de áudio barrados pelo cap no
    // mesmo período — o par (fps baixo, áudio descartado) distingue "loop
    // lento" de "apenas áudio barrado" no diagnóstico.
    let mut fps_window_start = Instant::now();
    let mut fps_window_frames: u32 = 0;
    let mut slow_streak: u32 = 0;
    let mut slow_warned_at: Option<Instant> = None;
    let mut audio_dropped: u32 = 0;
    // Janelas de 1 s desde o último "perf:" no log — o retrato periódico
    // (runs/s, renderer, fila e descartes de áudio) que faz QUALQUER log
    // carregar o diagnóstico sem precisar reproduzir com TRACE ligado.
    let mut perf_windows: u32 = 0;
    // Painel do modo dev (quando ligado no menu dev): fps a cada janela e
    // leituras de sistema throttled para 2 s (temperatura varre as zonas
    // térmicas do sysfs; RAM lê /proc/self/status).
    let mut sys_next = Instant::now();

    // Which note slot to save into once the next frame is ready — set at
    // click time, consumed after `core.run()` produces a real frame.
    let mut note_request: Option<u8> = None;
    // Debug capture lines up with --shot-frame (default: the very first
    // frame) so the saved page actually shows whatever --shot is inspecting,
    // not just a black boot frame.
    let debug_note_frame = spec.shot.as_ref().map_or(1, |(_, f)| *f).max(1);
    // The console: off until the player presses Power (plan revision —
    // picking a game from the shelf only inserts the cartridge, same as
    // real hardware, it doesn't boot itself); off again after a later
    // "Desligar", idling on snow until Eject either way (plan §3.3).
    // Exception: a plain `--shot` dev capture (not `--shot-off`/
    // `--debug-shot-pause`, both of which already returned above) exists to
    // inspect live gameplay, so it starts powered — there's no Power click
    // to send it in headless mode.
    let mut powered = spec.shot.is_some();
    cab.set_powered(powered);
    // The session clock (plan revision: "no tempo da sessao considerar o
    // tempo que o jogo esta rodando, com o power ligado") counts only while
    // powered on, not wall-clock since the cartridge went in — `powered_
    // elapsed` banks whatever was accrued across earlier power-on stretches
    // this session, `powered_since` is when the current stretch began (`None`
    // while off). Also the running total this session contributes to the
    // game's all-time playtime (`total_playtime_secs`) once it ends.
    // O Cheater Fish já passou nesta sessão (só roda no primeiro ligar).
    let session_start = Instant::now();
    let mut auto_power_done = false;
    let mut menu_hint_shown = false;
    let mut powered_elapsed = Duration::ZERO;
    let mut powered_since = powered.then(Instant::now);
    let mut static_level = OFF_STATIC_LEVEL;
    // Drives the one deliberate keyboard-typing exception (plan revision) —
    // the free-text note, a slot's caption, or a just-captured print's name
    // (see `NoteEdit`).
    let mut note_edit = NoteEdit::None;
    let mut editor = Editor::default();
    // A tela dos memory cards e o card sendo renomeado.
    let mut cards = CardsScreen::default();
    let mut card_rename: Option<PathBuf> = None;
    // Um menu por cima do jogo acabou de fechar: o jogo só volta a ver o
    // controle depois que os botões forem soltos.
    let mut pad_mute = false;
    let mut modal = Modal::None;
    // Set the instant "Printscreen" is clicked; the frame that's live once
    // `core.run()` next produces one gets cloned into `print_capture` below
    // and held there until the player finishes naming it (or cancels).
    let mut print_pending = false;
    let mut print_capture: Option<EmuFrame> = None;
    log::info!("running: entrada AV (composite) + tubo crt");
    // O core mora na thread dele; a interface continua a 60 fps com o
    // último quadro enquanto o PCSX Rearmed bloqueia (boot, FMV).
    let (core_tx, core_rx, worker_handle) = spawn_core_worker(core);
    let mut in_flight = false;
    // Som do leitor de CD (plano revision: "na hesitação do core ou atraso
    // do quadro, inserir o som de leitura do cd"): a última vez que um
    // quadro REAL chegou — `None` desde o ligar (o drive lê no boot). E o
    // plan revision "barulho do leitor tmb quando ocorre loading": loading
    // com tela animada NÃO hesita (frames seguem chegando), mas o jogo roda
    // LENTO enquanto o CD é lido em stream — quadros chegando com vão longo
    // ligam o loop por uma janela curta (o fade do som cobre a emenda).
    let cd_loop: Option<&'static [i16]> = crate::sfx::cd_seek_loop();
    let mut last_frame_at: Option<Instant> = None;
    let mut last_aspect = 4.0_f32 / 3.0;
    let mut drive_reading_until: Option<Instant> = None;
    // Leitura na era Rearmed: o core leve segue a 60 fps com o jogo esperando
    // o CD, então a leitura se deduz do CONTEÚDO — grade de luma idêntica
    // entre quadros + SPU calado por 1 s é o freeze clássico de loading (a
    // música para quando o drive tem o barramento), e a leitura da BIOS
    // depois do logo cai na mesma regra.
    let mut grid_prev: Vec<u8> = Vec::new();
    let mut grid_prev_valid = false;
    let mut grid_cur: Vec<u8> = Vec::new();
    let mut frozen_since: Option<Instant> = None;
    // O último quadro REAL (o core não é retido entre presents): buffer
    // REUTILIZADO entre frames — sem alocação de 1,2 MB a 60 fps (era o
    // `LastFrame::from_frame` inteiro por frame). XRGB8888 vem como o core
    // entregou (upload direto, zero-conversão); RGB565 é convertido aqui.
    let mut last_frame: Vec<u8> = Vec::new();
    let mut last_frame_dims: Option<(u32, u32)> = None;
    // Drena o quadro em voo antes de uma operação de estado (reset, estado,
    // cheat, card, disco, desligar): o worker termina o quadro corrente.
    macro_rules! drain_core {
        () => {{
            while in_flight {
                match core_rx.recv() {
                    Ok(out) => {
                        in_flight = false;
                        frames += 1;
                        if audio.queued_frames() < audio_cap {
                            sound.queue(&audio, cab, &out.audio);
                        }
                        if let Some(frame) = &out.frame {
                            store_into(frame, &mut last_frame);
                            last_frame_dims = Some((frame.width, frame.height));
                            last_aspect = out.aspect;
                        }
                    }
                    Err(_) => {
                        in_flight = false;
                        break;
                    }
                }
            }
        }};
    }

    // Flush do CARD 1 para a biblioteca (changed-only): o snapshot do
    // SAVE_RAM vai para o arquivo do card ENCAIXADO. Pontos de chamada:
    // troca quente (o card que sai guarda o que o jogo salvou nele),
    // migração de slot, e o passe periódico (crash perde no máximo 10 s).
    // (plan revision: "deixe perfeito" — antes disso, trocar A→B no meio
    // da sessão descartava os saves feitos no A.)
    let mut last_sram_flush: Option<Vec<u8>> = None;
    macro_rules! flush_card1 {
        () => {{
            if powered && current_card.is_some() {
                drain_core!();
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = core_tx.send(CoreCmd::Sram { tx });
                if let Ok(Some(sram)) = rx.recv() {
                    let used = crate::memcard::used_slots(&sram) as usize;
                    if last_sram_flush.as_ref() != Some(&sram) {
                        if let Some(dest) = current_card.clone() {
                            // Cinto e suspensor: NUNCA escrever card em
                            // branco por cima de card com saves. Qualquer
                            // caminho que produza esse par (seed perdido,
                            // sessão sem seed) é um bug — e o arquivo da
                            // biblioteca é a única cópia do save.
                            if let Err(why) = crate::memcard::overwrite_check(&dest, used) {
                                log::warn!("card 1: {why} — escrita cancelada");
                            } else if polystnx_domain::fsutil::write_atomic(&dest, &sram).is_ok() {
                                log::info!(
                                    "card 1: {} atualizado ({} bytes, {used} saves visíveis)",
                                    dest.display(),
                                    sram.len()
                                );
                                last_sram_flush = Some(sram);
                            }
                        }
                    }
                }
            }
        }};
    }

    macro_rules! menu_state {
        () => {
            game_menu::MenuState {
                powered,
                lid_open,
                analog: analog_on[0],
            }
        };
    }

    let exit = 'run: loop {
        // Descanso de tela: bloqueado só com o jogo de fato correndo.
        plat.set_playing(powered && !paused && modal == Modal::None && !plat.window_hidden());
        // A animação do memory card (plan revision: "ao inserir deve animar
        // entrando de baixo pra cima; ao ejetar, de cima pra baixo"): o
        // gatilho e o relógio correm AQUI, no primeiro statemente do laço —
        // INCONDICIONAL. Nas tentativas anteriores o drive morava em ramos
        // que o seletor/pause pulavam, e a animação nunca rodava em jogo.
        // O gatilho só dispara com a cena PRINCIPAL visível (modal fechado):
        // disparar com o seletor aberto era animar atrás do modal — quando
        // ele fechava, a animação já tinha terminado (o card "só aparecia").
        if modal == Modal::None {
            if let Some(inserting) = card_anim_pending.take() {
                log::info!("card anim: DISPARO inserting={inserting}");
                card_motion = Some((Instant::now(), inserting));
            }
        }
        if let Some((t0, inserting)) = card_motion {
            const SPAN_MS: f32 = 1100.0;
            let t = (t0.elapsed().as_secs_f32() * 1000.0 / SPAN_MS).min(1.0);
            if t >= 1.0 {
                log::info!("card anim: FIM inserting={inserting}");
                cab.set_card_motion(None);
                card_motion = None;
                // a ejeção só "solta" o card da tela quando ele terminou de
                // descer — limpar a label antes era o card sumindo no acto.
                if !inserting {
                    cab.set_card_labels(crate::memcard::card_name(None).as_deref());
                }
            } else {
                cab.set_card_motion(Some((if inserting { t } else { 1.0 - t }, inserting)));
            }
        }
        // Editing (text or a caption) is the one deliberate keyboard-typing
        // exception (plan revision) — while it's open, poll for composed
        // text/backspace/commit/cancel instead of gameplay input, so a key
        // meant for the editor doesn't also twitch the D-pad underneath it.
        if note_edit != NoteEdit::None {
            // Naming a fresh print (plan revision) renders in the modal, not
            // the notebook — everything else about polling/typing is shared.
            let in_modal = note_edit.in_modal();
            let te = plat.poll_text_entry();
            let (mut save, mut cancel) = match editor.osk.update(&te, &mut editor.field, plat) {
                OskOutcome::Quit => break 'run GameExit::Quit,
                OskOutcome::Commit => (true, false),
                OskOutcome::Cancel => (false, true),
                OskOutcome::Editing => (false, false),
            };
            editor.show(cab, note_edit);
            // O rename devolve o jogador ao picker (a lista mostra o nome
            // novo) — reaberto depois do fecho genérico do draft, adiante.
            let mut card_reopen: Option<PathBuf> = None;
            if let Some((x, y)) = te.click {
                let (ox, oy) = cab.window_to_output(x, y);
                let hit = if in_modal {
                    cab.hit_modal_button(ox, oy)
                } else {
                    cab.hit_pause_button(ox, oy)
                };
                match hit {
                    Some(PanelButton::PauseDraftSave) | Some(PanelButton::ModalConfirm) => {
                        save = true
                    }
                    Some(PanelButton::PauseDraftCancel) | Some(PanelButton::ModalCancel) => {
                        cancel = true
                    }
                    _ => {}
                }
            }
            if save {
                match note_edit {
                    NoteEdit::Text => {
                        let trimmed = editor.field.text().trim();
                        if trimmed.is_empty() {
                            delete_text_slot(&spec.notes_dir, &title, text_slot);
                            log::info!("text slot {text_slot}: cleared (saved empty)");
                        } else {
                            match save_text_slot(&spec.notes_dir, &title, text_slot, trimmed) {
                                Ok(()) => log::info!("text slot {text_slot}: saved"),
                                Err(e) => log::warn!("text slot {text_slot}: save failed: {e}"),
                            }
                        }
                        show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
                        // Uma anotação fixada muda no painel junto.
                        refresh_notes(
                            cab,
                            &spec.notes_dir,
                            &title,
                            note_slot,
                            text_slot,
                            &notes_meta,
                        );
                    }
                    NoteEdit::SlotName => {
                        notes_meta.slots.entry(note_slot).or_default().label =
                            editor.field.text().trim().to_string();
                        save_notes_meta(&spec.notes_dir, &title, &notes_meta);
                        show_note_slot(cab, &spec.notes_dir, &title, note_slot, &notes_meta);
                        log::info!("note slot {note_slot}: renamed");
                    }
                    NoteEdit::PrintName(print_slot) => {
                        if let Some(frame) = &print_capture {
                            match save_note_image(&spec.notes_dir, &title, print_slot, frame) {
                                Ok(_) => {
                                    notes_meta.slots.entry(print_slot).or_default().label =
                                        editor.field.text().trim().to_string();
                                    save_notes_meta(&spec.notes_dir, &title, &notes_meta);
                                    note_slot = print_slot;
                                    refresh_notes(
                                        cab,
                                        &spec.notes_dir,
                                        &title,
                                        note_slot,
                                        text_slot,
                                        &notes_meta,
                                    );
                                    log::info!("print: captured into slot {print_slot}");
                                }
                                Err(e) => log::warn!("print capture failed: {e}"),
                            }
                        }
                    }
                    NoteEdit::CardRename => {
                        if let Some(path) = card_rename.take() {
                            card_reopen = Some(path.clone());
                            match crate::memcard::rename(&path, editor.field.text().trim()) {
                                Ok(new_path) => {
                                    log::info!("card renomeado -> {}", new_path.display());
                                    // O card pode estar encaixado em
                                    // QUALQUER slot (o picker onde o
                                    // renomear foi acionado não importa):
                                    // quem aponta para o caminho velho
                                    // acompanha o novo — senão o slot fica
                                    // com o nome/adereço desatualizado e a
                                    // exclusividade nunca o enxerga.
                                    if current_card.as_deref() == Some(path.as_path()) {
                                        current_card = Some(new_path.clone());
                                    }
                                    card_reopen = Some(new_path);
                                    cab.set_card_labels(
                                        crate::memcard::card_name(current_card.as_deref())
                                            .as_deref(),
                                    );
                                }
                                Err(e) => {
                                    log::warn!("renomeando {}: {e}", path.display());
                                    let why = if e.kind() == std::io::ErrorKind::AlreadyExists {
                                        tr!(
                                            "there is already a card with that name",
                                            "já existe um card com esse nome"
                                        )
                                    } else {
                                        tr!("choose another name", "escolha outro nome")
                                    };
                                    cab.push_osd(
                                        &[tr!("NOT RENAMED", "NÃO RENOMEOU"), why],
                                        Duration::from_secs(3),
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if save || cancel {
                if note_edit == NoteEdit::CardRename && card_reopen.is_none() {
                    card_reopen = card_rename.take();
                }
                pad_mute = true;
                if in_modal {
                    cab.set_modal_draft(None, 0, "");
                    modal = Modal::None;
                    print_capture = None;
                    cab.clear_modal();
                } else {
                    cab.set_pause_draft(None, 0, "");
                }
                note_edit = NoteEdit::None;
                cab.set_osk(None);
                plat.stop_text_input(cab);
                if let Some(path) = card_reopen.take() {
                    // De volta à tela dos cards, no mesmo card.
                    modal = Modal::Cards;
                    cards.show(
                        cab,
                        &crate::dirs::memcards_dir(),
                        current_card.as_deref(),
                        Some(&path),
                    );
                }
            }
            if in_modal {
                let backdrop = if powered && last_frame_at.is_some() {
                    ModalBackdrop::Frame {
                        aspect_ratio: last_aspect,
                    }
                } else {
                    ModalBackdrop::Static(OFF_STATIC_LEVEL)
                };
                cab.present_modal(backdrop);
            } else {
                cab.present_pause();
            }
            pace_ui(&mut next, UI_FRAME, plat, cab);
            continue;
        }

        // A clicked panel/pause-book button becomes exactly the `UiEvent` its
        // key used to send — the match below doesn't need to know clicks
        // exist at all. Which set of buttons a click can land on depends on
        // `paused`: the pause book replaces the whole window (no side panel
        // drawn alongside it), so it has its own hit-test.
        let events: Vec<UiEvent> = plat
            .poll(&mut input, &cfg.keymap)
            .into_iter()
            .filter_map(|ev| match ev {
                UiEvent::Click(x, y) => {
                    let (ox, oy) = cab.window_to_output(x, y);
                    // The titlebar pair is drawn on every screen now —
                    // gameplay included (plan revision: "mostrar o fechar e
                    // minimizar em todas as telas"). Checked before every
                    // in-screen hit-test.
                    cab.try_tv_click(ox, oy);
                    if let Some(b) = cab.click_window_button(ox, oy) {
                        (b == WindowButton::Close).then_some(UiEvent::CloseRequested)
                    } else if modal != Modal::None {
                        // Not reachable during the naming step —
                        // that's `NoteEdit::PrintName`, polled
                        // via `poll_text_entry` instead (above), so `Click`
                        // never comes through `plat.poll()` while it's open.
                        match cab.hit_modal_button(ox, oy) {
                            Some(PanelButton::ModalSlot(i)) => Some(UiEvent::ModalPick(i)),
                            Some(PanelButton::ModalCancel) => Some(UiEvent::ModalCancel),
                            Some(PanelButton::ModalScrollUp) => Some(UiEvent::ModalScrollUp),
                            Some(PanelButton::ModalScrollDown) => Some(UiEvent::ModalScrollDown),
                            Some(PanelButton::CardNew) => Some(UiEvent::CardNew),
                            Some(PanelButton::CardUse) => Some(UiEvent::CardUse),
                            Some(PanelButton::CardRename) => Some(UiEvent::CardRename),
                            Some(PanelButton::CardDelete) => Some(UiEvent::CardDelete),
                            Some(PanelButton::CardDeleteConfirm) => {
                                Some(UiEvent::CardDeleteConfirm)
                            }
                            Some(PanelButton::CardDeleteCancel) => Some(UiEvent::CardDeleteCancel),
                            _ => None,
                        }
                    } else if paused {
                        // Not reachable here while `note_edit != None` — that
                        // branch polls via `poll_text_entry` instead (below
                        // the main match), so `Click` never comes through
                        // `plat.poll()` during it.
                        match cab.hit_pause_button(ox, oy) {
                            Some(PanelButton::PauseContinue) => Some(UiEvent::TogglePause),
                            Some(PanelButton::PauseNotePrev) => Some(UiEvent::NotePrev),
                            Some(PanelButton::PauseNoteNext) => Some(UiEvent::NoteNext),
                            Some(PanelButton::PauseWrite) => Some(UiEvent::NoteWriteStart),
                            Some(PanelButton::PauseNotePin) => Some(UiEvent::NotePinToggle),
                            Some(PanelButton::PauseNoteName) => Some(UiEvent::NoteNameStart),
                            Some(PanelButton::PauseTextPrev) => Some(UiEvent::TextPrev),
                            Some(PanelButton::PauseTextNext) => Some(UiEvent::TextNext),
                            Some(PanelButton::PauseTextPin) => Some(UiEvent::TextPinToggle),
                            Some(PanelButton::PauseTextDelete) => Some(UiEvent::TextDelete),
                            _ => None,
                        }
                    } else {
                        cab.hit_panel_button(ox, oy).and_then(|b| match b {
                            PanelButton::Power => Some(UiEvent::Quit),
                            PanelButton::Eject => Some(UiEvent::Eject),
                            PanelButton::Reset => Some(UiEvent::Reset),
                            PanelButton::Notebook => Some(UiEvent::TogglePause),
                            PanelButton::Cards1 => Some(UiEvent::OpenCards),
                            PanelButton::Analog1 => Some(UiEvent::AnalogToggle(0)),
                            PanelButton::PrintScreen => Some(UiEvent::OpenPrintModal),
                            PanelButton::SaveState => Some(UiEvent::OpenSaveModal),
                            PanelButton::LoadState => Some(UiEvent::OpenLoadModal),
                            PanelButton::PanelPhotoPrev => Some(UiEvent::PanelPinCycle {
                                photo: true,
                                forward: false,
                            }),
                            PanelButton::PanelPhotoNext => Some(UiEvent::PanelPinCycle {
                                photo: true,
                                forward: true,
                            }),
                            PanelButton::PanelTextPrev => Some(UiEvent::PanelPinCycle {
                                photo: false,
                                forward: false,
                            }),
                            PanelButton::PanelTextNext => Some(UiEvent::PanelPinCycle {
                                photo: false,
                                forward: true,
                            }),
                            // O resto é da tela inicial, do caderno ou dos
                            // diálogos: nunca está no painel do jogo.
                            _ => None,
                        })
                    }
                }
                other => Some(other),
            })
            .collect();
        // Sem som de jogo a tocar (desligado, pausado, menu aberto): o
        // dispositivo dorme, e o PipeWire pode suspender a saída.
        audio.set_paused(!powered || paused || modal != Modal::None);
        // Janela minimizada com o jogo correndo: pausa — emular e desenhar o
        // que ninguém vê é bateria jogada fora. Na volta o livro de pausa
        // está esperando, como se o jogador tivesse pausado.
        let mut events = std::collections::VecDeque::from(events);
        // O controle nos menus por cima do jogo (que está parado): os botões
        // viram os mesmos eventos dos cliques.
        let nav = plat.pad_nav();
        if modal != Modal::None {
            for n in nav {
                events.extend(modal_pad_event(cab, modal, &cards, n));
            }
        } else if paused {
            events.extend(nav.into_iter().filter_map(book_pad_event));
        }
        let overlay_was_open = paused || modal != Modal::None;
        // DEBUG: liga o console sozinho 3 s depois de abrir o jogo (o clique
        // no POWER, para testes automatizados da tela do Cheater Fish).
        if !auto_power_done
            && !powered
            && std::env::var_os("PSX_XPERIENCE_AUTOPOWER").is_some()
            && session_start.elapsed() > Duration::from_secs(3)
        {
            auto_power_done = true;
            events.push_back(UiEvent::Quit);
        }
        if plat.window_hidden()
            && powered
            && !paused
            && modal == Modal::None
            && !events.iter().any(|e| matches!(e, UiEvent::TogglePause))
        {
            log::info!("janela escondida: pausando o jogo");
            events.push_back(UiEvent::TogglePause);
        }
        // Sem mouse, o Menu do jogo é o único caminho até o botão de ligar:
        // com um controle ligado, a dica aparece uma vez por jogo.
        if !menu_hint_shown
            && spec.shot.is_none()
            && !overlay_was_open
            && session_start.elapsed() > Duration::from_secs(1)
            && plat.gamepad_count() > 0
        {
            menu_hint_shown = true;
            cab.push_osd(
                &[
                    tr!("HOLD SELECT+START", "SEGURE SELECT+START"),
                    tr!("game menu", "menu do jogo"),
                ],
                Duration::from_secs(5),
            );
        }
        while let Some(ev) = events.pop_front() {
            match ev {
                UiEvent::OpenGameMenu if !paused && modal == Modal::None => {
                    modal = Modal::GameMenu;
                    let rows: Vec<_> = game_menu::rows(menu_state!())
                        .into_iter()
                        .map(|(label, _)| (label.to_string(), true))
                        .collect();
                    cab.set_modal(tr!("Game menu", "Menu do jogo"), &rows);
                }
                UiEvent::PanelPinCycle { photo, forward } => {
                    if photo {
                        if let Some(s) =
                            cycle_pinned(&notes_meta.pinned_photos(), note_slot, forward)
                        {
                            note_slot = s;
                        }
                    } else if let Some(s) =
                        cycle_pinned(&notes_meta.pinned_texts(), text_slot, forward)
                    {
                        text_slot = s;
                    }
                    refresh_notes(
                        cab,
                        &spec.notes_dir,
                        &title,
                        note_slot,
                        text_slot,
                        &notes_meta,
                    );
                }
                UiEvent::ToggleLid => {
                    lid_open = !lid_open;
                    // Como o console original: abrir a tampa PARA o leitor
                    // (o jogo vê a bandeja abrir e para de ler; o disco para
                    // de girar); fechar faz o disco girar de volta e o jogo
                    // tenta recuperar o que estava lendo.
                    drain_core!();
                    let _ = core_tx.send(CoreCmd::TrayEject { ejected: lid_open });
                    cab.set_drive(lid_open, true);
                    cab.push_osd(
                        &[if lid_open {
                            tr!("LID OPEN — DRIVE STOPPED", "TAMPA ABERTA — LEITOR PARADO")
                        } else {
                            tr!("LID CLOSED — READING", "TAMPA FECHADA — LENDO")
                        }],
                        Duration::from_secs(2),
                    );
                }
                UiEvent::AnalogToggle(_) => {
                    // O botão ANALOG do DualShock: liga o modo analógico E a
                    // vibração de uma vez (o LED vermelho vira verde).
                    analog_on[0] = !analog_on[0];
                    let on = analog_on[0];
                    cab.set_analog_led(on);
                    // Troca de verdade o controle do core (DualShock x
                    // digital) e, ao ligar, vibra o pad — como o botão real
                    // faz ao entrar no modo analógico.
                    let _ = core_tx.send(CoreCmd::AnalogMode { on });
                    if on {
                        plat.rumble_pad(0, 40000, 40000);
                    }
                    cab.push_osd(
                        &[&tr!(
                            format!(
                                "ANALOG {} — sticks and rumble",
                                if on {
                                    tr!("ON", "LIGADO")
                                } else {
                                    tr!("OFF", "DESLIGADO")
                                }
                            ),
                            format!(
                                "ANALOG {} — analógico e vibração",
                                if on {
                                    tr!("ON", "LIGADO")
                                } else {
                                    tr!("OFF", "DESLIGADO")
                                }
                            )
                        )],
                        Duration::from_secs(2),
                    );
                }
                UiEvent::Quit => {
                    if powered {
                        // Desligar (plan §3.3): flush the cart, then the
                        // signal-off ritual. A second click while already off
                        // does nothing on purpose — it's Ligar (below) now.
                        // Cards persistem pelos ARQUIVOS do core (o
                        // SAVE_RAM é espelho de saída — escrever nele perde
                        // conteúdo); nada a descarregar aqui.
                        drain_core!();
                        if let Some(t) = powered_since.take() {
                            powered_elapsed += t.elapsed();
                        }
                        cab.set_session_time(powered_elapsed);
                        static_level = power_off_burst(plat, cab);
                        powered = false;
                        cab.set_powered(false);
                        log::info!("power off — eject to leave, click power to resume");
                    } else {
                        // Ligar de novo: same button as power off, now
                        // toggling back on — the game resumes exactly where
                        // it was, no reload. The "CH 3" banner flashes for a
                        // few seconds over the picture, the way a TV shows
                        // the channel when you tune it (plan revision).
                        // O core JÁ é acionado aqui, em paralelo ao ritual: o
                        // primeiro quadro chega junto com o fim da estática em
                        // vez de um "nada acontece" depois do clique.
                        // A luz do Power acende NO CLIQUE — antes do ritual.
                        cab.set_powered(true);
                        // Cheater Fish: a cada ligar, a tela de cheats (estilo
                        // GameShark) vem ANTES de o jogo começar — é o único
                        // lugar onde se escolhe cheats.
                        {
                            if cfg.cheater_fish {
                                match crate::cheater_fish::run(
                                    plat,
                                    cab,
                                    &title,
                                    &cheat_defs,
                                    &mut cheat_state,
                                )? {
                                    crate::cheater_fish::FishOutcome::Quit => {
                                        break 'run GameExit::Quit
                                    }
                                    // POWER durante o Cheater Fish: desliga sem
                                    // começar o jogo (e o acessório volta no
                                    // próximo ligar).
                                    crate::cheater_fish::FishOutcome::PowerOff => {
                                        cab.set_powered(false);
                                        continue;
                                    }
                                    // OPEN/CLOSE: ejeta e volta à estante, como
                                    // com o console desligado.
                                    crate::cheater_fish::FishOutcome::Eject => {
                                        cab.set_powered(false);
                                        if has_cartridge_art {
                                            cartridge_eject_animation(cab);
                                        }
                                        break 'run GameExit::Ejected { static_level };
                                    }
                                    crate::cheater_fish::FishOutcome::Start => {
                                        // O que ficou ligado vale a partir do
                                        // primeiro quadro: reset e reaplica
                                        // tudo, como no resto do runner.
                                        drain_core!();
                                        let _ = core_tx.send(CoreCmd::CheatReset);
                                        for (j, (def, &on)) in
                                            cheat_defs.iter().zip(&cheat_state).enumerate()
                                        {
                                            let _ = core_tx.send(CoreCmd::CheatSet {
                                                i: j as u32,
                                                on,
                                                code: def.code.to_string(),
                                            });
                                        }
                                        // Sem cheats não há escolha a guardar.
                                        if !cheat_defs.is_empty() {
                                            save_cheat_state(&cheat_path, &cheat_state);
                                        }
                                        cab.set_cheats(&cheat_rows(&cheat_defs, &cheat_state));
                                    }
                                }
                            }
                        }
                        if !in_flight {
                            let snap = pad_snapshot(&input, pad_mute, analog_on[0]);
                            let _ = core_tx.send(CoreCmd::Run { input: snap });
                            in_flight = true;
                        }
                        power_on_burst(plat, cab);
                        powered = true;
                        powered_since = Some(Instant::now());
                        cab.flash_ch3(CH3_FLASH);
                        log::info!("power on — resuming");
                    }
                }
                UiEvent::Eject => {
                    if powered {
                        // OPEN/CLOSE com o console ligado: só a tampa — mas
                        // como no console real, abrir PARA o leitor (o jogo
                        // vê a bandeja abrir) e fechar faz o disco voltar a
                        // girar e o jogo tentar recuperar.
                        lid_open = !lid_open;
                        drain_core!();
                        let _ = core_tx.send(CoreCmd::TrayEject { ejected: lid_open });
                        cab.set_drive(lid_open, true);
                    } else {
                        if has_cartridge_art {
                            cartridge_eject_animation(cab);
                        }
                        break 'run GameExit::Ejected { static_level };
                    }
                }
                UiEvent::CloseRequested => break 'run GameExit::Quit,
                UiEvent::Reset => {
                    if powered {
                        drain_core!();
                        let _ = core_tx.send(CoreCmd::Reset);
                        // Momentary rocker (plan revision) — springs back on
                        // its own next frame via `reset_pressed`/`RESET_SPRING`,
                        // same clock as the "feito!" flashes.
                        flash.insert(PanelButton::Reset, Instant::now());
                    }
                }
                UiEvent::TogglePause if powered => {
                    paused = !paused;
                    if paused {
                        // Load once on the way in; present_pause just
                        // redraws it every frame (plan §3.2/§3.4) — on
                        // whichever slots were last selected.
                        cab.set_pause_note(&title, NOTE_SLOTS as usize);
                        show_note_slot(cab, &spec.notes_dir, &title, note_slot, &notes_meta);
                        show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
                    }
                    log::info!("{}", if paused { "paused" } else { "resumed" });
                }
                UiEvent::NotePrev if paused && note_slot > 1 => {
                    note_slot -= 1;
                    show_note_slot(cab, &spec.notes_dir, &title, note_slot, &notes_meta);
                }
                UiEvent::NoteNext if paused && note_slot < NOTE_SLOTS => {
                    note_slot += 1;
                    show_note_slot(cab, &spec.notes_dir, &title, note_slot, &notes_meta);
                }
                UiEvent::NoteWriteStart if paused && !notes_meta.text_slot(text_slot).pinned => {
                    note_edit = NoteEdit::Text;
                    let text = read_text_slot(&spec.notes_dir, &title, text_slot);
                    editor.open(plat, cab, note_edit, &text.unwrap_or_default());
                }
                UiEvent::NotePinToggle if paused => {
                    let m = notes_meta.slots.entry(note_slot).or_default();
                    m.pinned = !m.pinned;
                    let now_pinned = m.pinned;
                    save_notes_meta(&spec.notes_dir, &title, &notes_meta);
                    show_note_slot(cab, &spec.notes_dir, &title, note_slot, &notes_meta);
                    // The panel's own notes block only features pinned slots
                    // now (plan revision) — recompute it so the change is
                    // already reflected once the player resumes, not stale
                    // until the next capture.
                    refresh_notes(
                        cab,
                        &spec.notes_dir,
                        &title,
                        note_slot,
                        text_slot,
                        &notes_meta,
                    );
                    log::info!(
                        "note slot {note_slot}: {}",
                        if now_pinned { "pinned" } else { "unpinned" }
                    );
                }
                UiEvent::NoteNameStart if paused => {
                    note_edit = NoteEdit::SlotName;
                    let label = notes_meta.slot(note_slot).label;
                    editor.open(plat, cab, note_edit, &label);
                }
                UiEvent::TextPrev if paused && text_slot > 1 => {
                    text_slot -= 1;
                    show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
                }
                UiEvent::TextNext if paused && text_slot < NOTE_SLOTS => {
                    text_slot += 1;
                    show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
                }
                UiEvent::TextPinToggle if paused => {
                    let m = notes_meta.text_slots.entry(text_slot).or_default();
                    m.pinned = !m.pinned;
                    let now_pinned = m.pinned;
                    save_notes_meta(&spec.notes_dir, &title, &notes_meta);
                    show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
                    // Same reasoning as `NotePinToggle`'s own refresh: the
                    // panel only features pinned slots, so a text pin
                    // toggle needs to reach it right away too.
                    refresh_notes(
                        cab,
                        &spec.notes_dir,
                        &title,
                        note_slot,
                        text_slot,
                        &notes_meta,
                    );
                    log::info!(
                        "text slot {text_slot}: {}",
                        if now_pinned { "pinned" } else { "unpinned" }
                    );
                }
                UiEvent::TextDelete if paused && !notes_meta.text_slot(text_slot).pinned => {
                    delete_text_slot(&spec.notes_dir, &title, text_slot);
                    show_text_slot(cab, &spec.notes_dir, &title, text_slot, &notes_meta);
                    log::info!("text slot {text_slot}: deleted");
                }
                UiEvent::OpenSaveModal if powered => {
                    modal = Modal::SaveSlot;
                    cab.set_modal(
                        tr!("Save state", "Salvar estado"),
                        &save_slot_rows(&spec.save_dir, &title),
                    );
                }
                UiEvent::OpenLoadModal if powered => {
                    modal = Modal::LoadSlot;
                    cab.set_modal(
                        tr!("Load state", "Carregar estado"),
                        &load_slot_rows(&spec.save_dir, &title),
                    );
                }
                UiEvent::OpenCards => {
                    // Troca quente (plan revision): funciona ligado — o SRAM
                    // do card atual é descarregado no arquivo dele antes do
                    // WriteMem do novo (o físico: puxa um card, encaixa
                    // outro; o jogo lê o que está no slot quando salva).
                    modal = Modal::Cards;
                    cards.confirm_delete = false;
                    cards.show(
                        cab,
                        &crate::dirs::memcards_dir(),
                        current_card.as_deref(),
                        current_card.as_deref(),
                    );
                }
                UiEvent::OpenPrintModal if powered => {
                    if all_slots_pinned(&notes_meta) {
                        log::warn!("print skipped: all {NOTE_SLOTS} slots pinned");
                        cab.push_osd(
                            &[
                                tr!("NO ROOM", "SEM ESPAÇO"),
                                tr!(
                                    "all 15 screenshots are pinned",
                                    "os 15 prints estão fixados"
                                ),
                            ],
                            Duration::from_secs(3),
                        );
                    } else {
                        // The actual capture happens once `core.run()` next
                        // produces a frame, below — same "wait for a real
                        // frame" pattern `--debug-note-capture` already uses.
                        print_pending = true;
                    }
                }
                UiEvent::ModalPick(i) => match modal {
                    // Save/load/print never have more than 15 rows — safe
                    // to narrow back to `u8`.
                    Modal::SaveSlot => {
                        let path = state_file(&spec.save_dir, &title, i as u8);
                        drain_core!();
                        let (st_tx, st_rx) = std::sync::mpsc::channel();
                        let _ = core_tx.send(CoreCmd::SaveState { tx: st_tx });
                        let saved = st_rx.recv().ok();
                        match saved.filter(|s| !s.is_empty()) {
                            Some(s) => match polystnx_domain::fsutil::write_atomic(&path, &s) {
                                Ok(_) => {
                                    log::info!("slot {i}: saved ({} KiB)", s.len() / 1024);
                                    // Carimbo do disco (plano §3.1): qual
                                    // disco estava no drive quando salvou.
                                    let _ = polystnx_domain::fsutil::write_atomic(
                                        disc_stamp_path(&spec.save_dir, &title, i as u8),
                                        disc_name(&spec.rom),
                                    );
                                    flash.insert(PanelButton::SaveState, Instant::now());
                                    modal = Modal::None;
                                    cab.clear_modal();
                                }
                                Err(e) => {
                                    log::warn!("slot {i}: save failed: {e}");
                                    cab.push_osd(
                                        &[
                                            tr!("NOT SAVED", "NÃO SALVOU"),
                                            tr!(
                                                "could not write the state",
                                                "erro ao gravar o state"
                                            ),
                                        ],
                                        Duration::from_secs(4),
                                    );
                                }
                            },
                            None => {
                                log::warn!("core doesn't support save states");
                                cab.push_osd(
                                    &[
                                        tr!("NOT SAVED", "NÃO SALVOU"),
                                        tr!("the core gave no state", "o núcleo não gerou o state"),
                                    ],
                                    Duration::from_secs(4),
                                );
                            }
                        }
                    }
                    Modal::LoadSlot => {
                        let path = state_file(&spec.save_dir, &title, i as u8);
                        if let Ok(stamp) =
                            fs::read_to_string(disc_stamp_path(&spec.save_dir, &title, i as u8))
                        {
                            if !same_disc(&stamp, &spec.rom) {
                                let cur = disc_name(&spec.rom);
                                log::warn!(
                                    "slot {i}: state é do disco {stamp} — o drive tem {cur}"
                                );
                                cab.push_osd(
                                    &[
                                        tr!("STATE FROM ANOTHER DISC", "STATE DE OUTRO DISCO"),
                                        &tr!(
                                            format!("saved on  {stamp}"),
                                            format!("salvo no  {stamp}")
                                        ),
                                        &tr!(
                                            format!("drive has  {cur}"),
                                            format!("drive tem  {cur}")
                                        ),
                                    ],
                                    Duration::from_secs(5),
                                );
                            }
                        }
                        match fs::read(&path) {
                            Ok(s) if !s.is_empty() => {
                                drain_core!();
                                let _ = core_tx.send(CoreCmd::LoadState { bytes: s });
                                log::info!("slot {i}: loaded");
                                flash.insert(PanelButton::LoadState, Instant::now());
                                modal = Modal::None;
                                cab.clear_modal();
                            }
                            // An empty/rejected slot just stays disabled in the
                            // modal — nothing to load, nothing changes.
                            Ok(_) => {
                                log::warn!("slot {i}: core rejected the state");
                                cab.push_osd(
                                    &[
                                        tr!("NOT LOADED", "NÃO CARREGOU"),
                                        tr!("state empty or refused", "state vazio ou recusado"),
                                    ],
                                    Duration::from_secs(4),
                                );
                            }
                            Err(e) => {
                                log::warn!("slot {i}: não leu o state: {e}");
                                cab.push_osd(
                                    &[
                                        tr!("NOT LOADED", "NÃO CARREGOU"),
                                        tr!("slot empty or unreadable", "slot vazio ou ilegível"),
                                    ],
                                    Duration::from_secs(4),
                                );
                            }
                        }
                    }
                    Modal::PrintSlot => {
                        let picked = i as u8 + 1; // modal rows are 0-based, slots 1..=15
                        if !notes_meta.slot(picked).pinned {
                            note_edit = NoteEdit::PrintName(picked);
                            editor.open(plat, cab, note_edit, "");
                        }
                    }
                    Modal::Cards => {
                        // Escolher na lista só troca o destaque.
                        cards.selected = i as usize;
                        cards.confirm_delete = false;
                        cards.show(
                            cab,
                            &crate::dirs::memcards_dir(),
                            current_card.as_deref(),
                            None,
                        );
                    }
                    Modal::GameMenu => {
                        modal = Modal::None;
                        cab.clear_modal();
                        // O A que escolheu a linha não chega ao jogo.
                        pad_mute = true;
                        let row = game_menu::rows(menu_state!()).into_iter().nth(i as usize);
                        // Rodam já, na ordem, antes do que estava na fila.
                        for e in row.into_iter().flat_map(|(_, evs)| evs).rev() {
                            events.push_front(e);
                        }
                    }
                    Modal::None => {}
                },
                UiEvent::CardNew if modal == Modal::Cards => {
                    let dir = crate::dirs::memcards_dir();
                    match crate::memcard::create_blank(&dir) {
                        Ok(path) => {
                            log::info!("card {}: criado", path.display());
                            cab.push_osd(
                                &[tr!("CARD CREATED", "CARD CRIADO")],
                                Duration::from_secs(2),
                            );
                            cards.confirm_delete = false;
                            cards.show(cab, &dir, current_card.as_deref(), Some(&path));
                        }
                        Err(e) => {
                            log::warn!("card novo: {e}");
                            cab.push_osd(
                                &[
                                    tr!("NOT CREATED", "NÃO CRIOU"),
                                    tr!("could not write the card", "erro ao gravar o card"),
                                ],
                                Duration::from_secs(3),
                            );
                        }
                    }
                }
                UiEvent::CardUse if modal == Modal::Cards => {
                    let Some(path) = cards.selected_path().cloned() else {
                        continue;
                    };
                    if current_card.as_deref() == Some(path.as_path()) {
                        // Ejetar: o que o jogo salvou vai para o arquivo do
                        // card e o slot fica em branco — a API do core não
                        // tem "sem card", então o jogo vê um card vazio até
                        // outro ser encaixado.
                        if powered {
                            drain_core!();
                            flush_card1!();
                            // Ao vivo: core recriado com o slot
                            // vazio (zeros — o core formata no
                            // primeiro acesso do jogo/BIOS).
                            let (d_tx, d_rx) = std::sync::mpsc::channel();
                            let _ = core_tx.send(CoreCmd::ReseedCards {
                                core_path: spec.core.clone(),
                                disc: disc_path.clone(),
                                bios_dir: spec.system_dir.clone(),
                                save_dir: spec.save_dir.clone(),
                                card1: Some(vec![0u8; crate::memcard::CARD_SIZE]),
                                eject_tray: lid_open,
                                analog: analog_on[0],
                                tx: d_tx,
                            });
                            pending_reseed = Some(d_rx);
                        } else {
                            flush_card1!();
                            let _ = core_tx.send(CoreCmd::WriteMem {
                                id: MEMORY_SAVE_RAM,
                                bytes: vec![0; crate::memcard::CARD_SIZE],
                            });
                        }
                        current_card = None;
                        card_anim_pending = Some(false);
                        cab.push_osd(
                            &[tr!("CARD EJECTED", "CARD EJETADO")],
                            Duration::from_secs(2),
                        );
                    } else {
                        // Usar: encaixa no slot e o nome vai no adesivo. O
                        // card que sai leva antes o que o jogo salvou nele.
                        let name =
                            crate::memcard::card_name(Some(path.as_path())).unwrap_or_default();
                        if crate::memcard::inspect(&path).is_none() {
                            cab.push_osd(
                                &[
                                    tr!("INVALID CARD", "CARD INVÁLIDO"),
                                    tr!(
                                        "the file is not a memory card",
                                        "o arquivo não é um memory card"
                                    ),
                                ],
                                Duration::from_secs(3),
                            );
                            continue;
                        }
                        if powered {
                            drain_core!();
                            let mut bytes = vec![0u8; crate::memcard::CARD_SIZE];
                            match std::fs::read(&path) {
                                Ok(b) if b.len() == crate::memcard::CARD_SIZE => bytes = b,
                                Ok(_) => {
                                    cab.push_osd(
                                        &[
                                            tr!("INVALID CARD", "CARD INVÁLIDO"),
                                            tr!("it is not 128 KB", "não tem 128 KB"),
                                        ],
                                        Duration::from_secs(3),
                                    );
                                    continue;
                                }
                                Err(e) => {
                                    log::warn!("card: lendo {}: {e}", path.display());
                                    continue;
                                }
                            }
                            let (d_tx, d_rx) = std::sync::mpsc::channel();
                            let _ = core_tx.send(CoreCmd::ReseedCards {
                                core_path: spec.core.clone(),
                                disc: disc_path.clone(),
                                bios_dir: spec.system_dir.clone(),
                                save_dir: spec.save_dir.clone(),
                                card1: Some(bytes),
                                eject_tray: lid_open,
                                analog: analog_on[0],
                                tx: d_tx,
                            });
                            pending_reseed = Some(d_rx);
                            current_card = Some(path.clone());
                        } else {
                            flush_card1!();
                            seat_card(&core_tx, &mut current_card, path.clone());
                        }
                        card_anim_pending = Some(true);
                        cab.set_card_labels(
                            crate::memcard::card_name(current_card.as_deref()).as_deref(),
                        );
                        cab.push_osd(&[&format!("CARD: {name}")], Duration::from_secs(2));
                    }
                    // Fecha a tela: o encaixe e a ejeção animam na hora.
                    modal = Modal::None;
                    cab.clear_modal();
                }
                UiEvent::CardRename if modal == Modal::Cards => {
                    let Some(path) = cards.selected_path().cloned() else {
                        continue;
                    };
                    note_edit = NoteEdit::CardRename;
                    let name = crate::memcard::card_name(Some(path.as_path()));
                    card_rename = Some(path);
                    editor.open(plat, cab, note_edit, &name.unwrap_or_default());
                }
                UiEvent::CardDelete if modal == Modal::Cards => {
                    let seated = current_card.is_some()
                        && cards.selected_path().map(PathBuf::as_path) == current_card.as_deref();
                    if seated {
                        // O card encaixado é o save vivo do jogo.
                        cab.push_osd(
                            &[
                                tr!("CARD IN USE", "CARD EM USO"),
                                tr!(
                                    "eject the card before deleting",
                                    "ejete o card antes de apagar"
                                ),
                            ],
                            Duration::from_secs(3),
                        );
                    } else if cards.selected_path().is_some() {
                        cards.confirm_delete = true;
                        cards.show(
                            cab,
                            &crate::dirs::memcards_dir(),
                            current_card.as_deref(),
                            None,
                        );
                    }
                }
                UiEvent::CardDeleteCancel if modal == Modal::Cards => {
                    cards.confirm_delete = false;
                    cards.show(
                        cab,
                        &crate::dirs::memcards_dir(),
                        current_card.as_deref(),
                        None,
                    );
                }
                UiEvent::CardDeleteConfirm if modal == Modal::Cards && cards.confirm_delete => {
                    cards.confirm_delete = false;
                    if let Some(path) = cards.selected_path().cloned() {
                        match crate::memcard::delete(&path) {
                            Ok(()) => {
                                log::info!("card {}: apagado", path.display());
                                cab.push_osd(
                                    &[tr!("CARD DELETED", "CARD APAGADO")],
                                    Duration::from_secs(2),
                                );
                            }
                            Err(e) => {
                                log::warn!("card {}: apagando: {e}", path.display());
                                cab.push_osd(
                                    &[
                                        tr!("NOT DELETED", "NÃO APAGOU"),
                                        tr!(
                                            "could not delete the file",
                                            "erro ao apagar o arquivo"
                                        ),
                                    ],
                                    Duration::from_secs(3),
                                );
                            }
                        }
                    }
                    cards.show(
                        cab,
                        &crate::dirs::memcards_dir(),
                        current_card.as_deref(),
                        None,
                    );
                }
                UiEvent::ModalCancel if modal == Modal::Cards && cards.confirm_delete => {
                    // B no meio da confirmação só desiste de apagar.
                    cards.confirm_delete = false;
                    cards.show(
                        cab,
                        &crate::dirs::memcards_dir(),
                        current_card.as_deref(),
                        None,
                    );
                }
                UiEvent::ModalScrollUp | UiEvent::ModalScrollDown if modal == Modal::Cards => {
                    let last = cards.list.len().saturating_sub(1);
                    cards.selected = if matches!(ev, UiEvent::ModalScrollUp) {
                        cards.selected.saturating_sub(1)
                    } else {
                        (cards.selected + 1).min(last)
                    };
                    cards.confirm_delete = false;
                    cards.show(
                        cab,
                        &crate::dirs::memcards_dir(),
                        current_card.as_deref(),
                        None,
                    );
                }
                UiEvent::ModalCancel => {
                    modal = Modal::None;
                    print_capture = None;
                    cab.clear_modal();
                }
                UiEvent::ModalScrollUp if modal != Modal::None => cab.scroll_modal(-1),
                UiEvent::ModalScrollDown if modal != Modal::None => cab.scroll_modal(1),
                // The rest only make sense with the console on (or, for the
                // pause-book trio, only while actually paused); ignored
                // otherwise. `Click` never reaches this match — it's already
                // resolved into one of the arms above (or dropped) before
                // the loop.
                UiEvent::TogglePause
                | UiEvent::OpenGameMenu
                | UiEvent::OpenSaveModal
                | UiEvent::OpenLoadModal
                | UiEvent::OpenPrintModal
                | UiEvent::ModalScrollUp
                | UiEvent::ModalScrollDown
                | UiEvent::CardNew
                | UiEvent::CardUse
                | UiEvent::CardRename
                | UiEvent::CardDelete
                | UiEvent::CardDeleteConfirm
                | UiEvent::CardDeleteCancel
                | UiEvent::NotePrev
                | UiEvent::NoteNext
                | UiEvent::NoteWriteStart
                | UiEvent::NotePinToggle
                | UiEvent::NoteNameStart
                | UiEvent::TextPrev
                | UiEvent::TextNext
                | UiEvent::TextPinToggle
                | UiEvent::TextDelete
                | UiEvent::Click(..)
                | UiEvent::MouseUp(..)
                | UiEvent::MouseMove(..) => {}
            }
        }
        if overlay_was_open && !paused && modal == Modal::None {
            pad_mute = true;
        }
        // Diálogo aberto pelo controle já nasce com uma linha em destaque.
        if !matches!(modal, Modal::None | Modal::Cards)
            && plat.last_input_was_pad()
            && cab.modal_cursor().is_none()
        {
            cab.move_modal_cursor(0, 1);
        }
        pad_mute = pad_mute && !plat.pad_released();
        // The command legend only changes when a "(feito!)" flash starts or
        // ends — rebuilding its
        // Strings at 60fps for an unchanged panel was churn (perf pass).
        let flashing_now = flash.values().any(|t| t.elapsed() < FLASH_DURATION);
        if Some(flashing_now) != prev_sig {
            cab.set_commands(&command_rows(&flash));
            prev_sig = Some(flashing_now);
        }
        cab.set_reset_pressed(reset_pressed(&flash));

        // Bússola do loop (ver declaração): a cada 10 s, o ramo atual no
        // log — o travamento congelava o jogo com a main thread viva e
        // ninguém sabia em qual ramo ela estava girando.
        if Instant::now() >= estado_next {
            estado_next = Instant::now() + Duration::from_secs(10);
            let estado = if paused {
                "pausa"
            } else if modal != Modal::None {
                "modal"
            } else {
                "jogo"
            };
            log::info!(
                "estado: {estado} | in_flight={in_flight} | frames={frames} | tampa={}",
                lid_open
            );
        }

        if !powered {
            cab.set_session_time(live_session_time(powered_elapsed, powered_since));
            // O picker de memory cards (e a fila de ações/confirmação) vive
            // no console DESLIGADO — a trava física — então o modal tem de
            // ser apresentado NESTE ramo: sem isto ele era criado e nunca
            // aparecia (e os cliques nele não roteavam — o modal_buttons
            // só se atualiza no present).
            if modal != Modal::None {
                cab.present_modal(ModalBackdrop::Static(OFF_STATIC_LEVEL));
            } else {
                cab.present_static(OFF_STATIC_LEVEL);
            }
            pace_ui(&mut next, UI_FRAME, plat, cab);
            continue;
        }

        if !paused && modal == Modal::None {
            // Consome o quadro pronto ANTES de alimentar o worker de novo:
            // enviando antes de consumir no mesmo passe, o try_recv nunca
            // apanha o worker (que leva uns ms por frame) e o consumo caía
            // sempre no passe seguinte — cada frame levava DOIS budgets de
            // pacing, 30 fps cravados.
            if in_flight {
                if let Ok(out) = core_rx.try_recv() {
                    in_flight = false;
                    frames += 1;
                    // Vigia da câmera lenta: janela de 1 s de quadros
                    // consumidos. Janela furada (pausa/modal seguraram o
                    // passe — vão > 2 s) não avalia, só recomeça.
                    fps_window_frames += 1;
                    let window = fps_window_start.elapsed();
                    if window >= Duration::from_secs(1) {
                        fps_window_start = Instant::now();
                        let fps = fps_window_frames as f64 / window.as_secs_f64();
                        fps_window_frames = 0;
                        // Retrato de 10 em 10 s: um log qualquer da sessão
                        // carrega runs/s, renderer e saúde do áudio — o
                        // "continuou lento" da próxima vez vem com números.
                        perf_windows += 1;
                        if perf_windows >= 10 {
                            perf_windows = 0;
                            log::info!(
                                "perf: ~{fps:.0} runs/s | renderer {} | fila de áudio {} \
                                 quadros | descartados {audio_dropped}",
                                cab.renderer_name(),
                                audio.queued_frames()
                            );
                            audio_dropped = 0;
                        }
                        // Painel do modo dev: fps fresco a cada janela; as
                        // leituras de temperatura/RAM no máximo a cada 2 s.
                        if cab.perf_overlay() && Instant::now() >= sys_next {
                            sys_next = Instant::now() + Duration::from_secs(2);
                            cab.set_perf_readout(
                                fps.round() as u32,
                                polystnx_platform::sysinfo::cpu_temp_celsius(),
                                polystnx_platform::sysinfo::process_ram_mb(),
                            );
                        }
                        // Boot de BIOS hesita de verdade — só vigia depois
                        // do console assentar (10 s do ligar).
                        let booted =
                            powered_since.is_some_and(|t| t.elapsed() > Duration::from_secs(10));
                        if booted && window < Duration::from_secs(2) && fps < 55.0 {
                            slow_streak += 1;
                            if slow_streak >= 3
                                && slow_warned_at
                                    .is_none_or(|t| t.elapsed() > Duration::from_secs(60))
                            {
                                slow_streak = 0;
                                slow_warned_at = Some(Instant::now());
                                log::warn!(
                                    "core abaixo da velocidade real: ~{fps:.0} fps — o jogo \
                                     roda em câmera lenta (renderer: {}, áudio descartado: \
                                     {audio_dropped} quadros)",
                                    cab.renderer_name()
                                );
                                // O aviso vive no log, com fps,
                                // renderer e descartes de áudio.
                                audio_dropped = 0;
                            }
                        } else {
                            slow_streak = 0;
                        }
                    }
                    if spec.debug_note_capture && frames == debug_note_frame {
                        note_request = Some(note_slot);
                    }
                    if audio.queued_frames() < audio_cap && !cfg.mute_game {
                        sound.queue(&audio, cab, &out.audio);
                    } else if !cfg.mute_game {
                        // Cap cheio: o quadro de áudio é descartado (a
                        // alternativa, bloquear, atrasaria o core). Conta
                        // para o vigia da câmera lenta — descartes em massa
                        // = produção acima do consumo real.
                        audio_dropped += 1;
                    }

                    if let Some(frame) = &out.frame {
                        // Quadro chegando LENTO (vão > ~70 ms = menos de ~14
                        // fps): o jogo está preso no CD — leitor lendo.
                        if last_frame_at.is_some_and(|t| t.elapsed() > Duration::from_millis(70)) {
                            drive_reading_until = Some(Instant::now() + Duration::from_millis(150));
                        }
                        last_frame_at = Some(Instant::now());
                        // O clique do "Printscreen" que estava pendente segura
                        // ESTE quadro (o primeiro depois do clique) e abre a
                        // modal de slots — a captura original do fluxo antigo.
                        if print_pending {
                            print_capture = Some(frame.clone());
                            print_pending = false;
                            modal = Modal::PrintSlot;
                            cab.set_modal(
                                tr!("Where to save the screenshot?", "Onde salvar o print?"),
                                &print_slot_rows(&spec.notes_dir, &title, &notes_meta),
                            );
                        }
                        let dims = (frame.width, frame.height);
                        if Some(dims) != last_dims {
                            log::info!(
                                "core framebuffer: {}x{} ({:?})",
                                dims.0,
                                dims.1,
                                frame.format
                            );
                            last_dims = Some(dims);
                        }
                        // XRGB8888: o FrameRef EMPRESTA os pixels do core
                        // (zero-cópia); RGB565: converte no buffer. Em ambos
                        // o buffer fica guardado para o "reapresenta" — a
                        // cópia extra só no caminho do empréstimo (no
                        // RGB565 o store_into de cima JÁ guardou; guardar
                        // de novo era converter o quadro duas vezes).
                        let fref: FrameRef = if frame.format == EmuFormat::Xrgb8888 {
                            // Zero-cópia: o FrameRef EMPRESTA os pixels do
                            // core diretamente.
                            FrameRef {
                                width: frame.width,
                                height: frame.height,
                                pitch: frame.width as usize * 4,
                                format: PlatFormat::Xrgb8888,
                                pixels: &frame.pixels,
                            }
                        } else {
                            store_into(frame, &mut last_frame);
                            FrameRef {
                                width: frame.width,
                                height: frame.height,
                                pitch: frame.width as usize * 4,
                                format: PlatFormat::Xrgb8888,
                                pixels: &last_frame,
                            }
                        };
                        cab.set_session_time(live_session_time(powered_elapsed, powered_since));
                        cab.present_frame(&fref, out.aspect);
                        if frame.format == EmuFormat::Xrgb8888 {
                            store_into(frame, &mut last_frame);
                        }
                        last_frame_dims = Some((frame.width, frame.height));
                        last_aspect = out.aspect;

                        // Tela congelada + áudio mudo = o jogo lendo o CD —
                        // liga o leitor por uma janela rolante; o fade do
                        // loop cobre a emenda.
                        luma_grid(&last_frame, frame.width, frame.height, &mut grid_cur);
                        let same = grid_prev_valid
                            && grid_prev.len() == grid_cur.len()
                            && grid_prev
                                .iter()
                                .zip(&grid_cur)
                                .all(|(a, b)| a.abs_diff(*b) <= 8);
                        let frozen = same && audio_mudo(&out.audio);
                        frozen_since = if frozen {
                            Some(*frozen_since.get_or_insert(Instant::now()))
                        } else {
                            None
                        };
                        if frozen_since.is_some_and(|t| t.elapsed() > Duration::from_millis(1000)) {
                            drive_reading_until = Some(Instant::now() + Duration::from_millis(400));
                        }
                        std::mem::swap(&mut grid_prev, &mut grid_cur);
                        grid_prev_valid = true;

                        if let Some(slot) = note_request.take() {
                            match save_note_image(&spec.notes_dir, &title, slot, frame) {
                                Ok(_) => {
                                    refresh_notes(
                                        cab,
                                        &spec.notes_dir,
                                        &title,
                                        note_slot,
                                        text_slot,
                                        &notes_meta,
                                    );
                                    log::info!("note: captured into slot {slot}");
                                }
                                Err(e) => log::warn!("note capture failed: {e}"),
                            }
                        }

                        // A captura do --shot acontece num quadro REAL (um
                        // dupe não regenera a imagem; contamos runs e
                        // capturamos no primeiro Some depois do alvo).
                        if frames >= spec.shot.as_ref().map_or(u32::MAX, |(_, at)| *at) {
                            if let Some((path, _)) = &spec.shot {
                                if let Some((w, h)) = last_frame_dims {
                                    let fref = FrameRef {
                                        width: w,
                                        height: h,
                                        pitch: w as usize * 4,
                                        format: PlatFormat::Xrgb8888,
                                        pixels: &last_frame,
                                    };
                                    cab.capture_bmp(&fref, last_aspect, path)
                                        .map_err(|e| anyhow!(e.to_string()))?;
                                    log::info!("wrote {} after {} frames", path.display(), frames);
                                }
                                break 'run GameExit::Quit;
                            }
                        }
                    }
                }
            }
            // Mantém o worker alimentado: um Run em voo por vez. No FIM do
            // passe — o quadro em voo é consumido no próximo, a tempo do
            // pacing, sem desperdiçar uma iteração por frame.
            if !in_flight {
                let snap = pad_snapshot(&input, pad_mute, analog_on[0]);
                let _ = core_tx.send(CoreCmd::Run { input: snap });
                in_flight = true;
            }
            // Flush periódico do card 1 (a cada ~10 s ligado): crash perde
            // no máximo a última janela — o card da biblioteca sempre tem
            // quase tudo (o mesmo esquema do auto-save do RetroArch).
            if powered && frames > 0 && frames.is_multiple_of(600) {
                flush_card1!();
            }
            // Vibração: o core pede pela interface de rumble do libretro e o
            // gamepad da entrada 1 obedece — SÓ com o ANALOG ligado
            // (desligado = digital, sem vibração; igual ao DualShock). A
            // força é reapresentada a cada quadro enquanto o jogo quiser.
            if powered && analog_on[0] {
                for (port, (strong, weak)) in polystnx_emulation::rumble().into_iter().enumerate() {
                    if strong > 0 || weak > 0 {
                        plat.rumble_pad(port, strong, weak);
                    }
                }
            }
            // ReseedCards concluiu? O core novo nasceu SEM cheats — a
            // reaplicação é o mesmo cinto-e-suspensório do toggle (drain +
            // CheatReset + CheatSet na ordem do estado).
            if let Some(rx) = &pending_reseed {
                match rx.try_recv() {
                    Ok(true) => {
                        pending_reseed = None;
                        drain_core!();
                        let _ = core_tx.send(CoreCmd::CheatReset);
                        for (j, (def, &on)) in cheat_defs.iter().zip(&cheat_state).enumerate() {
                            let _ = core_tx.send(CoreCmd::CheatSet {
                                i: j as u32,
                                on,
                                code: def.code.to_string(),
                            });
                        }
                    }
                    Ok(false) => {
                        // Sem core novo: o worker encerra a sessão no
                        // próximo Run — nada a reaplicar aqui.
                        pending_reseed = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => pending_reseed = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
            // Sem quadro novo (worker ocupado no boot/FMV), reapresenta o
            // último: o gabinete segue vivo e o disco continua girando.
            if let Some((w, h)) = last_frame_dims {
                let fref = FrameRef {
                    width: w,
                    height: h,
                    pitch: w as usize * 4,
                    format: PlatFormat::Xrgb8888,
                    pixels: &last_frame,
                };
                cab.set_session_time(live_session_time(powered_elapsed, powered_since));
                cab.present_frame(&fref, last_aspect);
            }
            // O drive "lê" em três casos: hesitação do core (mais de 250 ms
            // sem quadro real — boot, FMV pesada, máquina fraca), quadros
            // chegando lento (vão > 70 ms: loading com o jogo correndo
            // devagar no CD em stream) e tela congelada + áudio mudo por
            // 1 s (era Rearmed: o core leve não hesita, o freeze de loading
            // revela — ver o bloco do quadro). Com a tampa aberta o leitor
            // está PARADO — nada de som de leitura.
            if let Some(loop_samples) = cd_loop {
                let hesitating = !lid_open
                    && (last_frame_at.is_none_or(|t| t.elapsed() > Duration::from_millis(250))
                        || drive_reading_until.is_some_and(|t| Instant::now() < t));
                cab.tick_cd_noise(hesitating, loop_samples, crate::sfx::RATE);
            }
        } else if paused {
            // Paused, not stepping: the book, not a frozen game frame.
            cab.present_pause();
            if let Some(loop_samples) = cd_loop {
                cab.tick_cd_noise(false, loop_samples, crate::sfx::RATE);
            }
        } else {
            // A save/load-state or print slot picker is open (plan
            // revision): the modal, frozen same as the book is — composto
            // sobre o ÚLTIMO quadro do jogo, dentro da TV.
            cab.present_modal(ModalBackdrop::Frame {
                aspect_ratio: last_aspect,
            });
        }

        pace_frame(&mut next, frame_time);
    };

    // ÚLTIMA leitura do SRAM — ANTES de derrubar o core. O Rearmed NÃO
    // escreve os arquivos pcsx-card*.mcd depois do boot (provado em probe:
    // o deinit deixa o arquivo com o conteúdo semeado) — o save vive no
    // card interno, cuja única via de leitura é o SAVE_RAM. O arquivo é só
    // INPUT de boot; a persistência é do frontend (o mesmo esquema do
    // auto-save do RetroArch). Card em branco nunca sai por cima de card
    // com saves.
    {
        drain_core!();
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = core_tx.send(CoreCmd::Sram { tx });
        if let Ok(Some(sram)) = rx.recv() {
            if let Some(dest) = &current_card {
                let used = crate::memcard::used_slots(&sram) as usize;
                if let Err(why) = crate::memcard::overwrite_check(dest, used) {
                    log::warn!("card 1: {why} — escrita cancelada");
                } else if polystnx_domain::fsutil::write_atomic(dest, &sram).is_ok() {
                    log::info!(
                        "card 1: {} sincronizado no fim da sessão ({} bytes, {used} saves visíveis)",
                        dest.display(),
                        sram.len()
                    );
                }
            }
        }
    }
    // (o drain acima é o último uso destes estados — consome-os pro lint)
    let _ = (frames, in_flight, last_aspect, last_frame_dims);
    drop(core_tx);
    let _ = worker_handle.join();
    // O ARQUIVO do core é stale por definição (o core não o escreve) —
    // nada de copiá-lo para a biblioteca (era destrutivo: sobrescrevia o
    // card com o seed do boot). Sem card encaixado, some (slot vazio).
    let core_card1 = crate::dirs::memcards_dir().join(MC1_SHARED_FILE);
    if current_card.is_none() && core_card1.exists() {
        let _ = std::fs::remove_file(&core_card1);
    }
    // CARD 2 (limitação do core): o Rearmed não expõe o segundo card via
    // memória (id 1 = RTC = None — provado), então não há leitura em vida
    // e o arquivo dele nunca é escrito pelo core. O card 2 persiste pelo
    // SEED do boot (o jogo lê o que a biblioteca der); o que o JOGO salvar
    // no slot 2 vive apenas até o fim da sessão. Nada de copiar o arquivo
    // stale para o card da biblioteca.
    // Bank whatever powered-on stretch was still running (exiting while on,
    // e.g. window closed mid-session) and add it to the all-time total.
    if let Some(t) = powered_since.take() {
        powered_elapsed += t.elapsed();
    }
    add_playtime(&spec.save_dir, &title, powered_elapsed.as_secs());

    log::info!("game loop done");
    Ok(exit)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sanitize_dir_name_never_escapes_the_parent() {
        use super::sanitize_dir_name;
        assert_eq!(sanitize_dir_name(".."), "___");
        assert_eq!(sanitize_dir_name("."), "___");
        assert_eq!(sanitize_dir_name(" ... "), "___");
        assert_eq!(sanitize_dir_name("../etc"), ".._etc");
        assert_eq!(sanitize_dir_name("Super Game (USA)."), "Super Game (USA)");
        assert!(sanitize_dir_name(&"ã".repeat(300)).len() <= 200);
    }

    use super::{
        add_playtime, audio_mudo, cheat_state_path, cycle_pinned, delete_text_slot, frame_to_rgb8,
        game_dir, legacy_note_text_path, load_cheat_state, luma_grid, migrate_legacy_text_notes,
        note_dir, note_slot_path, note_text_slot_path, read_text_slot, rom_title, save_cheat_state,
        save_note_image, save_text_slot, state_file, total_playtime_secs, CardsScreen, EmuFrame,
    };
    use polystnx_emulation::PixelFormat as EmuFormat;

    fn scratch_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("polystnx-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cheat_state_round_trips_through_disk() {
        let dir = scratch_dir("cheats");
        let path = dir.join("test.cheats");

        save_cheat_state(&path, &[true, false, true]);
        assert_eq!(load_cheat_state(&path, 3), vec![true, false, true]);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_defaults_everything_off() {
        let path = std::env::temp_dir().join("polystnx-cheat-test-missing.cheats");
        assert_eq!(load_cheat_state(&path, 2), vec![false, false]);
    }

    #[test]
    fn playtime_accumulates_across_sessions() {
        let dir = scratch_dir("playtime");
        assert_eq!(total_playtime_secs(&dir, "Game"), 0);

        add_playtime(&dir, "Game", 90);
        assert_eq!(total_playtime_secs(&dir, "Game"), 90);

        add_playtime(&dir, "Game", 30);
        assert_eq!(total_playtime_secs(&dir, "Game"), 120);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn playtime_zero_seconds_skips_the_write() {
        let dir = scratch_dir("playtime-zero");
        add_playtime(&dir, "Game", 0);
        assert!(!game_dir(&dir, "Game").join("playtime.txt").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn card_library_lists_mcr_files_and_marks_the_current() {
        let dir = scratch_dir("cards");
        // Um card válido (128 KB com o "MC") e um arquivo lixo.
        let mut card = vec![0u8; 131_072];
        card[0..2].copy_from_slice(b"MC");
        std::fs::write(dir.join("Cartão 1.mcr"), card).unwrap();
        std::fs::write(dir.join("RPG.mcr"), b"b").unwrap();
        std::fs::write(dir.join("leia-me.txt"), b"not a card").unwrap();

        let (one, rpg) = (dir.join("Cartão 1.mcr"), dir.join("RPG.mcr"));
        let mut screen = CardsScreen::default();
        let view = screen.reload(&dir, Some(&rpg), None);
        assert_eq!(screen.list, [one.clone(), rpg.clone()]);
        assert_eq!(view.cards[0].name, "Cartão 1");
        assert!(view.cards[0].valid && view.cards[0].used.is_empty());
        assert!(!view.cards[1].valid);
        assert_eq!((view.selected, view.seated), (0, Some(1)));

        // O destaque vai para o card pedido e não escapa da lista quando um
        // card some.
        assert_eq!(screen.reload(&dir, None, Some(&rpg)).selected, 1);
        std::fs::remove_file(&rpg).unwrap();
        let view = screen.reload(&dir, Some(&rpg), None);
        assert_eq!((view.selected, view.seated), (0, None));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pinned_notes_cycle_around() {
        assert_eq!(cycle_pinned(&[], 1, true), None);
        assert_eq!(cycle_pinned(&[2, 5, 9], 5, true), Some(9));
        assert_eq!(cycle_pinned(&[2, 5, 9], 9, true), Some(2));
        assert_eq!(cycle_pinned(&[2, 5, 9], 2, false), Some(9));
        // Slot aberto sem fixar: o painel mostra o primeiro, e anda dele.
        assert_eq!(cycle_pinned(&[2, 5, 9], 1, true), Some(5));
    }

    #[test]
    fn card_name_generator_skips_existing() {
        let dir = scratch_dir("card-name");
        let make = |n: u32| {
            let mut card = vec![0u8; 131_072];
            card[0..2].copy_from_slice(b"MC");
            std::fs::write(dir.join(format!("Cartão {n}.mcr")), card).unwrap();
        };
        assert_eq!(
            crate::memcard::create_blank(&dir).unwrap().file_name(),
            Some(std::ffi::OsStr::new("Cartão 1.mcr"))
        );
        make(1);
        assert_eq!(
            crate::memcard::create_blank(&dir).unwrap().file_name(),
            Some(std::ffi::OsStr::new("Cartão 2.mcr"))
        );
        make(2);
        assert_eq!(
            crate::memcard::create_blank(&dir).unwrap().file_name(),
            Some(std::ffi::OsStr::new("Cartão 3.mcr"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rom_title_is_the_file_stem() {
        assert_eq!(
            rom_title(std::path::Path::new("/roms/Super Mario World (USA).sfc")),
            "Super Mario World (USA)"
        );
    }

    #[test]
    fn frame_to_rgb8_decodes_rgb565_bit_layout() {
        // Pure red, green, blue, white — 5-6-5 packed little-endian.
        let px: [u16; 4] = [0xF800, 0x07E0, 0x001F, 0xFFFF];
        let mut pixels = Vec::with_capacity(8);
        for p in px {
            pixels.extend_from_slice(&p.to_le_bytes());
        }
        let frame = EmuFrame {
            width: 4,
            height: 1,
            pitch: 8,
            format: EmuFormat::Rgb565,
            pixels,
        };
        let img = frame_to_rgb8(&frame);
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0]);
        assert_eq!(img.get_pixel(2, 0).0, [0, 0, 255]);
        assert_eq!(img.get_pixel(3, 0).0, [255, 255, 255]);
    }

    #[test]
    fn note_slots_save_independently() {
        let dir = scratch_dir("notes");
        let frame = EmuFrame {
            width: 2,
            height: 2,
            pitch: 4,
            format: EmuFormat::Rgb565,
            pixels: vec![0u8; 4 * 2],
        };

        assert!(!note_slot_path(&dir, "Aladdin", 1).is_file());
        save_note_image(&dir, "Aladdin", 1, &frame).unwrap();
        save_note_image(&dir, "Aladdin", 15, &frame).unwrap();
        assert!(note_dir(&dir, "Aladdin").join("01.png").is_file());
        assert!(note_dir(&dir, "Aladdin").join("15.png").is_file());
        // Slot 2 is untouched — the two saves above didn't spill into it.
        assert!(!note_slot_path(&dir, "Aladdin", 2).is_file());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn text_slot_round_trips_and_deletes() {
        let dir = scratch_dir("notes-text-slot");

        assert_eq!(read_text_slot(&dir, "Aladdin", 1), None);
        save_text_slot(&dir, "Aladdin", 1, "primeira nota").unwrap();
        save_text_slot(&dir, "Aladdin", 15, "outra nota").unwrap();
        assert_eq!(
            read_text_slot(&dir, "Aladdin", 1),
            Some("primeira nota".to_string())
        );
        assert_eq!(
            read_text_slot(&dir, "Aladdin", 15),
            Some("outra nota".to_string())
        );
        // Slot 2 was never written — reading it back is empty, not an error.
        assert_eq!(read_text_slot(&dir, "Aladdin", 2), None);

        // Overwriting a slot replaces its content, doesn't append to it.
        save_text_slot(&dir, "Aladdin", 1, "nota substituida").unwrap();
        assert_eq!(
            read_text_slot(&dir, "Aladdin", 1),
            Some("nota substituida".to_string())
        );

        delete_text_slot(&dir, "Aladdin", 1);
        assert_eq!(read_text_slot(&dir, "Aladdin", 1), None);
        assert!(!note_text_slot_path(&dir, "Aladdin", 1).is_file());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn whitespace_only_text_slot_reads_back_as_empty() {
        let dir = scratch_dir("notes-text-blank");
        save_text_slot(&dir, "Aladdin", 1, "   \n  ").unwrap();
        assert_eq!(read_text_slot(&dir, "Aladdin", 1), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_notas_txt_migrates_into_numbered_slots() {
        let dir = scratch_dir("notes-migrate");
        let legacy_dir = note_dir(&dir, "Aladdin");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::write(
            legacy_note_text_path(&dir, "Aladdin"),
            "primeira pagina\n\nsegunda pagina\n\n",
        )
        .unwrap();

        migrate_legacy_text_notes(&dir, "Aladdin");

        assert_eq!(
            read_text_slot(&dir, "Aladdin", 1),
            Some("primeira pagina".to_string())
        );
        assert_eq!(
            read_text_slot(&dir, "Aladdin", 2),
            Some("segunda pagina".to_string())
        );
        // The original file survives the migration untouched.
        assert!(legacy_note_text_path(&dir, "Aladdin").is_file());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn migration_is_a_noop_once_any_text_slot_exists() {
        let dir = scratch_dir("notes-migrate-noop");
        std::fs::create_dir_all(note_dir(&dir, "Aladdin")).unwrap();
        std::fs::write(legacy_note_text_path(&dir, "Aladdin"), "pagina antiga\n\n").unwrap();
        save_text_slot(&dir, "Aladdin", 1, "ja no formato novo").unwrap();

        migrate_legacy_text_notes(&dir, "Aladdin");

        // Migration must not have touched slot 1 (already occupied) or
        // spilled the legacy page into slot 2.
        assert_eq!(
            read_text_slot(&dir, "Aladdin", 1),
            Some("ja no formato novo".to_string())
        );
        assert_eq!(read_text_slot(&dir, "Aladdin", 2), None);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn note_dir_sanitizes_path_hostile_titles() {
        let dir = scratch_dir("notes-sanitize");
        let d = note_dir(&dir, "Foo/Bar: The \"Game\"?");
        // A single direct child of `dir` — no path traversal, no nested
        // directories from the slashes/colons in the title.
        assert_eq!(d.parent(), Some(dir.as_path()));
        assert!(!d.file_name().unwrap().to_string_lossy().contains('/'));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_paths_are_grouped_by_game_with_plain_names() {
        let dir = scratch_dir("saves-layout");
        let title = "Aladdin";

        // All under saves_dir/<title>/, not a flat file per kind at the
        // root — same folder-per-game shape as notes.
        assert_eq!(
            state_file(&dir, title, 3),
            game_dir(&dir, title).join("3.state")
        );
        assert_eq!(
            cheat_state_path(&dir, title),
            game_dir(&dir, title).join("cheats.txt")
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn game_dir_sanitizes_path_hostile_titles() {
        let dir = scratch_dir("saves-sanitize");
        let d = game_dir(&dir, "Foo/Bar: The \"Game\"?");
        assert_eq!(d.parent(), Some(dir.as_path()));
        assert!(!d.file_name().unwrap().to_string_lossy().contains('/'));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A grade tem tamanho fixo, distingue tela viva de parada e reflete
    /// luma — é ela que liga o leitor na era Rearmed (freeze de loading).
    #[test]
    fn luma_grid_separates_frozen_from_alive() {
        let black = vec![0u8; 8 * 8 * 4];
        let (mut a, mut b) = (Vec::new(), Vec::new());
        luma_grid(&black, 8, 8, &mut a);
        luma_grid(&black, 8, 8, &mut b);
        assert_eq!(a.len(), 48 * 36);
        assert!(a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= 8));

        // Metade da tela branca: quadro vivo — a grade muda além da tolerância.
        let mut split = black.clone();
        for y in 0..4 {
            for x in 0..8 {
                split[(y * 8 + x) * 4..(y * 8 + x) * 4 + 3].fill(255);
            }
        }
        luma_grid(&split, 8, 8, &mut b);
        assert!(a.iter().zip(&b).any(|(x, y)| x.abs_diff(*y) > 8));
        assert!(b.iter().any(|&l| l > 200));
    }

    /// Mudo = pico do quadro abaixo do ruído; 512 é o limiar.
    #[test]
    fn audio_mudo_judges_by_peak() {
        assert!(audio_mudo(&[]));
        assert!(audio_mudo(&[0; 2940]));
        assert!(audio_mudo(&[100, -100, 511, -511]));
        assert!(!audio_mudo(&[0, 0, 512]));
        assert!(!audio_mudo(&[-2000, 0, 0]));
    }
}
