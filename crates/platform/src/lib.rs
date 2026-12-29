//! Platform layer: everything OS- and SDL-specific. Nothing above this line in
//! the architecture knows SDL exists.

mod audio;
mod cabinet;
mod input;
mod padnav;
pub mod sysinfo;
pub mod tr;

pub use audio::AudioOut;
pub use cabinet::{
    kit, ui_font::Ui, Cabinet, CardEntry, CardSaveRow, CardsView, FrameRef, HltbBar, HltbBars,
    IgdbSection, ModalBackdrop, Osk, OskOutcome, PadFocus, PanelButton, PanelSection, Picture,
    PixelFormat, Screen, SettingsButton, SettingsPanelInfo, ShelfButton, ShelfPanelInfo, TextField,
    TvControl, TvPower, TvSound, TvSpeaker, UpdateArrow, WindowButton, BRAND,
};
pub use input::{Input, KeyMap, PadButton, PadInput, PadMap, UiEvent, MAX_PORTS};
// The SDL gamepad button enum, for callers that hold a captured press
// (`MenuInput::captured_pad`) — the app crate doesn't link SDL itself.
pub use sdl3::gamepad::Button as GamepadBtn;
pub use sdl3::rect::Rect;

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use sdl3::event::Event;
use sdl3::gamepad::{Axis, Button as PadBtn, Gamepad};
use sdl3::joystick::JoystickId;
use sdl3::mouse::MouseButton;
use thiserror::Error;

/// Diagnóstico de engasgo, gateado por `PSX_XPERIENCE_TRACE=1` na hora de rodar.
/// Com ele ligado, warns apontam qual fase estourou o budget do frame:
/// `poll_*` (fila de eventos SDL + gamepad), `present` (submissão/vsync de
/// GPU — estourar aqui aponta para compositor/tela, não para o app) e o
/// atraso de frame no `pace_frame` (loop não fechou o budget por qualquer
/// motivo). Sem a variável, o custo é um `OnceLock` lido uma vez.
pub fn trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("PSX_XPERIENCE_TRACE").is_some_and(|v| v != "0"))
}

/// Cronometra o escopo onde vive e, com o trace ligado, avisa se passar de
/// ~2 ms. `None` (sem custo) quando desligado.
pub(crate) struct TraceSpan {
    name: &'static str,
    start: Instant,
}

impl TraceSpan {
    pub(crate) fn new(name: &'static str) -> Option<Self> {
        trace_enabled().then_some(Self {
            name,
            start: Instant::now(),
        })
    }
}

impl Drop for TraceSpan {
    fn drop(&mut self) {
        let took = self.start.elapsed();
        if took > Duration::from_millis(2) {
            log::warn!(
                "trace: {} levou {:.1} ms",
                self.name,
                took.as_secs_f64() * 1e3
            );
        }
    }
}

/// Left-button-down position, in window coordinates, or `None` for anything
/// else. Shared between `poll` and `poll_menu` so the SDL event match isn't
/// duplicated.
/// Left button UP position, in window coordinates — completes the pad drag
/// between the console's controller entries (`UiEvent::MouseUp`).
fn mouse_up_at(event: &Event) -> Option<(i32, i32)> {
    match event {
        Event::MouseButtonUp {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => Some((*x as i32, *y as i32)),
        _ => None,
    }
}

/// A ordem das portas numa partida em curso, a partir dos ids conectados
/// agora (`present`, na ordem do SDL). Quem está em `order` e saiu deixa a
/// vaga; cada id novo ocupa a primeira vaga (herdando o "já jogou" de quem
/// saiu, em `engaged`) e só depois vai para o fim. Devolve os ids presentes
/// na ordem das portas.
fn reorder_for_game(
    order: &mut Vec<JoystickId>,
    engaged: &mut Vec<JoystickId>,
    present: &[JoystickId],
) -> Vec<JoystickId> {
    let mut fresh: std::collections::VecDeque<JoystickId> = present
        .iter()
        .filter(|id| !order.contains(id))
        .copied()
        .collect();
    for slot in order.iter_mut() {
        if present.contains(slot) {
            continue;
        }
        let Some(new_id) = fresh.pop_front() else {
            break;
        };
        if engaged.contains(slot) {
            engaged.push(new_id);
        }
        *slot = new_id;
    }
    order.extend(fresh);
    order
        .iter()
        .filter(|id| present.contains(id))
        .copied()
        .collect()
}

fn left_click_at(event: &Event) -> Option<(i32, i32)> {
    match event {
        Event::MouseButtonDown {
            mouse_btn: MouseButton::Left,
            x,
            y,
            ..
        } => Some((*x as i32, *y as i32)),
        _ => None,
    }
}

/// Right-button-down position, in window coordinates — the text fields'
/// "colar aqui" gesture, mirroring `left_click_at`.
fn right_click_at(event: &Event) -> Option<(i32, i32)> {
    match event {
        Event::MouseButtonDown {
            mouse_btn: MouseButton::Right,
            x,
            y,
            ..
        } => Some((*x as i32, *y as i32)),
        _ => None,
    }
}

/// What `poll_menu` should do with keydowns this call. Mouse click + gamepad
/// nav (`MENU_PAD_MAP`) drive `Nav` regardless — no keyboard shortcuts left
/// for navigation itself. `CaptureKey` is the one deliberate exception: its
/// whole job is recording a keyboard key to bind for gameplay input, so it's
/// the only mode `poll_menu` still reads keydowns for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuMode {
    /// Grid/list browsing: mouse click, gamepad d-pad/buttons, and the mouse
    /// wheel (mapped to `Up`/`Down`) are the only inputs.
    Nav,
    /// Rebinding a control: the next key pressed OR gamepad button pressed
    /// comes back raw in `captured_key`/`captured_pad`; Escape cancels instead
    /// of being captured.
    CaptureKey,
}

/// A directional / confirm / back intent from the selector's controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuNav {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    /// START do controle.
    Start,
    /// Os botões de cima e da esquerda do controle (Y e X).
    Y,
    X,
    /// SELECT do controle.
    Select,
    /// Os gatilhos L2 e R2, como botões.
    TabPrev,
    TabNext,
    PageUp,
    PageDown,
    Home,
    End,
}

/// One step of the Konami code, input-agnostic — arrows on the keyboard,
/// d-pad on the pad, and the closing B/A either as letter keys or as the
/// pad's East/South (the menu Back/Confirm).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KonamiStep {
    Up,
    Down,
    Left,
    Right,
    B,
    A,
}

/// The code itself (plan revision: "deve ser ultra secreto — konami code na
/// tela inicial do app").
const KONAMI: [KonamiStep; 10] = [
    KonamiStep::Up,
    KonamiStep::Up,
    KonamiStep::Down,
    KonamiStep::Down,
    KonamiStep::Left,
    KonamiStep::Right,
    KonamiStep::Left,
    KonamiStep::Right,
    KonamiStep::B,
    KonamiStep::A,
];

/// What one press did to the in-progress Konami sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KonamiFeed {
    /// Matched the expected step; the sequence is still short of complete.
    Advanced,
    /// The final A landed — the code just completed.
    Completed,
    /// Wrong step; the progress reset (to 1 if the press itself starts the
    /// code, i.e. an Up, else to 0).
    Mismatch,
}

/// Um controle ligado, como a tela de controles o mostra.
#[derive(Debug, Clone)]
pub struct GamepadInfo {
    pub name: String,
    pub family: PadFamily,
}

/// De quem é o controle: decide o nome impresso em cada botão.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadFamily {
    Xbox,
    PlayStation,
    Nintendo,
    Generic,
}

/// One frame's worth of menu input.
#[derive(Default)]
pub struct MenuInput {
    pub quit: bool,
    pub nav: Vec<MenuNav>,
    /// The Konami code (↑↑↓↓←→←→BA) completed this frame — arrow keys on
    /// the keyboard plus B/A, or the pad equivalent (d-pad + East/South).
    /// Only tracked while [`Platform::set_konami_watch`] is on, so screens
    /// that opt out never see a swallowed input or a completed sequence.
    /// The app uses it to unlock the dev mode; nothing else reacts to it.
    pub konami: bool,
    /// Set only when `poll_menu` was called with `capture_key: true` and a
    /// key went down this frame: its raw SDL name, for rebinding a control.
    pub captured_key: Option<String>,
    /// Same capture mode, gamepad side: a gamepad button went down this
    /// frame — the settings screen binds whichever arrives first, key or
    /// pad button.
    pub captured_pad: Option<PadInput>,
    /// A entrada do console (0 ou 1) do controle que apertou `captured_pad`.
    pub captured_pad_port: Option<usize>,
    /// Set only in capture mode: Escape cancels the capture instead of being
    /// captured as the new binding.
    pub capture_cancelled: bool,
    /// Left click this frame, in window coordinates (see `UiEvent::Click`).
    pub click: Option<(i32, i32)>,
    /// Right click this frame, in window coordinates — the screens use it
    /// only where right-click means something (the text fields' "colar").
    /// A posição atual do cursor em coordenadas de janela — o hover da
    /// estante (o botão de play na capa sob o mouse) é contínuo, não um
    /// evento. `None` só quando nada sabe dizer onde o cursor está.
    pub pointer: Option<(i32, i32)>,
    pub right_click: Option<(i32, i32)>,
}

/// One frame's worth of input while writing a free-text note (`Platform::
/// poll_text_entry`) — the pause book's note editor, the one deliberate
/// keyboard-typing exception (plan revision: everything else is
/// mouse/gamepad only).
#[derive(Default)]
pub struct TextEntryInput {
    pub quit: bool,
    /// Composed text typed this frame — usually one character, sometimes
    /// more (IME, paste-like input methods), sometimes empty.
    pub typed: String,
    pub backspace: bool,
    /// Cmd/Ctrl+V this frame: the clipboard's text, sanitized for a
    /// single-line field (control characters dropped), or `None` when no
    /// paste happened / the clipboard couldn't be read.
    pub paste: Option<String>,
    /// Cmd/Ctrl+C this frame — the caller copies the field's whole content
    /// (these drafts have no selection to honor).
    pub copy: bool,
    /// Os botões do controle apertados neste quadro, para o [`Osk`]; START e
    /// B já saem também como `commit` e `cancel`.
    pub pad: Vec<MenuNav>,
    /// Return/Enter — commit the draft.
    pub commit: bool,
    /// Escape — discard the draft.
    pub cancel: bool,
    /// Left click this frame, in window coordinates.
    pub click: Option<(i32, i32)>,
}

/// Drops control characters from pasted text. Every text field in the app
/// is single-line, and a token copied with a trailing newline (the usual
/// way to get one) would otherwise smuggle it into the draft.
fn sanitize_paste(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// The clipboard's text, sanitized for a single-line field. `None` when the
/// clipboard can't be read or has nothing left worth pasting. Free function
/// because it's called mid-`poll_iter`, with `event_pump` still borrowed.
fn clipboard_paste(video: &sdl3::VideoSubsystem) -> Option<String> {
    let text = video.clipboard().clipboard_text().ok()?;
    let clean = sanitize_paste(&text);
    (!clean.is_empty()).then_some(clean)
}

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("SDL error: {0}")]
    Sdl(String),
}

impl From<sdl3::Error> for PlatformError {
    fn from(e: sdl3::Error) -> Self {
        PlatformError::Sdl(e.to_string())
    }
}

impl From<String> for PlatformError {
    fn from(e: String) -> Self {
        PlatformError::Sdl(e)
    }
}

/// Owns the SDL context and its subsystems. Create one, keep it alive for the
/// whole process.
/// Se `event` é o jogador mexendo em algo — o que acorda as telas paradas
/// do ritmo ocioso ([`Platform::idle_for`]). Eixos analógicos e sensores
/// ficam DE FORA (o ruído do stick chega sem parar e manteria a tela
/// "ativa" para sempre) e conectar/desconectar controle também (um pad que
/// cai e volta nunca deixaria a tela descansar): o primeiro botão apertado
/// já conta.
fn is_player_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Window { .. }
            | Event::KeyDown { .. }
            | Event::KeyUp { .. }
            | Event::TextEditing { .. }
            | Event::TextInput { .. }
            | Event::MouseMotion { .. }
            | Event::MouseButtonDown { .. }
            | Event::MouseButtonUp { .. }
            | Event::MouseWheel { .. }
            | Event::JoyButtonDown { .. }
            | Event::JoyButtonUp { .. }
            | Event::JoyHatMotion { .. }
            | Event::GamepadButtonDown { .. }
            | Event::GamepadButtonUp { .. }
            | Event::GamepadTouchpadDown { .. }
            | Event::GamepadTouchpadMotion { .. }
            | Event::FingerDown { .. }
            | Event::FingerMotion { .. }
            | Event::FingerUp { .. }
            | Event::PenDown { .. }
            | Event::PenMotion { .. }
    )
}

/// Mudança de visibilidade da janela: `Some(true)` minimizada/escondida,
/// `Some(false)` de volta. `Occluded` fica de fora de propósito: no
/// gamescope do Steam Deck e com outra janela por cima no macOS ele chega
/// em situações em que o jogador ainda está olhando para o app.
fn window_hidden_change(event: &Event) -> Option<bool> {
    use sdl3::event::WindowEvent as W;
    match event {
        Event::Window { win_event, .. } => match win_event {
            W::Minimized | W::Hidden => Some(true),
            W::Restored | W::Shown | W::Exposed | W::Maximized | W::FocusGained => Some(false),
            _ => None,
        },
        _ => None,
    }
}

pub struct Platform {
    pub sdl: sdl3::Sdl,
    pub video_subsystem: sdl3::VideoSubsystem,
    pub audio_subsystem: sdl3::AudioSubsystem,
    event_pump: sdl3::EventPump,
    /// O acorde Select+Start, que abre o Menu do jogo.
    chord: padnav::Chord,
    /// O último input foi de controle (botão), e não de teclado ou mouse: o
    /// anel de foco só aparece para quem está usando o controle.
    last_input_pad: bool,
    /// Partida em curso ([`Platform::set_game_session`]): os pads que já
    /// estavam ligados na largada — herdam o "já jogou" de quem sai.
    game_engaged: Option<Vec<JoystickId>>,
    /// Partida em curso: a ordem das portas por id. Quem desconecta deixa a
    /// vaga marcada aqui; o próximo pad que aparece (o mesmo controle volta
    /// com id NOVO) ocupa essa vaga — senão P1 e P2 ficavam trocados até o
    /// fim da partida depois de um Bluetooth que dormiu.
    game_order: Vec<JoystickId>,
    /// Último input do jogador (ver [`is_player_input`]).
    last_activity: Instant,
    /// Janela minimizada/escondida (ver [`window_hidden_change`]).
    window_hidden: bool,
    /// Jogo correndo: o descanso de tela fica bloqueado.
    playing: bool,
    /// O que o SDL sabe agora sobre o descanso de tela (só chama ao mudar).
    screensaver_blocked: bool,
    gamepad_subsystem: sdl3::GamepadSubsystem,
    /// Open gamepads, in order — index n drives port n. Paired with the
    /// `JoystickId` each was opened from, so a device change only touches the
    /// pads that actually left or arrived (see `refresh_gamepads_if_changed`).
    gamepads: Vec<(JoystickId, Gamepad)>,
    /// The full id list SDL reported on the last gamepad sync — the diff
    /// basis that keeps a connect/disconnect flap from reopening anything.
    seen_ids: Vec<JoystickId>,
    /// A gamepad appeared or left since the last sync; the next `poll*` call
    /// resolves it against `seen_ids` (cheap check, zero cost while idle).
    devices_pending: bool,
    /// Rising-edge tracking for `poll_menu`'s gamepad buttons.
    menu_prev: [bool; MENU_PAD_MAP.len()],
    /// O mesmo para os gatilhos L2 e R2.
    trigger_prev: [bool; 2],
    /// A última posição conhecida do cursor (janela), para o hover da
    /// estante — estado contínuo, atualizado a cada `poll_menu`.
    menu_pointer: Option<(i32, i32)>,
    /// Testing hook headless: quando `Some`, sobrepõe a posição real do
    /// cursor que o `poll_menu` reporta (não há mouse de verdade lá).
    debug_pointer: Option<(i32, i32)>,
    /// O mapa de cada controle, pela entrada em que ele está (ver
    /// [`Platform::set_pad_map`]).
    pad_maps: [PadMap; MAX_PORTS],
    /// Os gatilhos apertados agora: o SDL avisa a cada milímetro, e a captura
    /// só quer o aperto.
    triggers_down: Vec<(JoystickId, Axis)>,
    /// Whether `poll_menu` is currently watching for the Konami code — on
    /// only while the app's idle (home) screen runs, so the sequence never
    /// half-triggers (or swallows a pad Back/Confirm) anywhere else.
    konami_watch: bool,
    /// How much of [`KONAMI`] is currently matched, while `konami_watch` is
    /// on — an index into the sequence, reset on any wrong step.
    konami_step: usize,
    /// Cliques sintéticos agendados (testes de UI) pendentes de disparo.
    scheduled_clicks: Vec<(Instant, i32, i32)>,
    scheduled_keys: Vec<(Instant, sdl3::keyboard::Keycode)>,
}

/// Quanto um gatilho (L2/R2) precisa descer para valer como apertado.
const TRIGGER: i16 = 8192;

fn pad_held(pad: &Gamepad, input: PadInput) -> bool {
    match input {
        PadInput::Button(b) => pad.button(b),
        PadInput::LeftTrigger => pad.axis(Axis::TriggerLeft) >= TRIGGER,
        PadInput::RightTrigger => pad.axis(Axis::TriggerRight) >= TRIGGER,
    }
}

/// `btn` apertado para os menus: o analógico esquerdo também vale como as
/// setas do direcional.
fn menu_held(pad: &Gamepad, btn: PadBtn) -> bool {
    let (axis, sign) = match btn {
        PadBtn::DPadLeft => (Axis::LeftX, -1),
        PadBtn::DPadRight => (Axis::LeftX, 1),
        PadBtn::DPadUp => (Axis::LeftY, -1),
        PadBtn::DPadDown => (Axis::LeftY, 1),
        _ => return pad.button(btn),
    };
    pad.button(btn) || padnav::stick_points(pad.axis(axis), sign)
}

const MENU_PAD_MAP: [(PadBtn, MenuNav); 12] = [
    (PadBtn::DPadUp, MenuNav::Up),
    (PadBtn::DPadDown, MenuNav::Down),
    (PadBtn::DPadLeft, MenuNav::Left),
    (PadBtn::DPadRight, MenuNav::Right),
    (PadBtn::South, MenuNav::Confirm),
    (PadBtn::East, MenuNav::Back),
    (PadBtn::LeftShoulder, MenuNav::PageUp),
    (PadBtn::RightShoulder, MenuNav::PageDown),
    (PadBtn::Start, MenuNav::Start),
    (PadBtn::Back, MenuNav::Select),
    (PadBtn::North, MenuNav::Y),
    (PadBtn::West, MenuNav::X),
];

/// A keydown's Konami step, when it has one — arrow keys for the directions,
/// the letters B and A for the finish (the classic keyboard form of the
/// code).
fn konami_key_step(k: sdl3::keyboard::Keycode) -> Option<KonamiStep> {
    use sdl3::keyboard::Keycode;
    match k {
        Keycode::Up => Some(KonamiStep::Up),
        Keycode::Down => Some(KonamiStep::Down),
        Keycode::Left => Some(KonamiStep::Left),
        Keycode::Right => Some(KonamiStep::Right),
        Keycode::B => Some(KonamiStep::B),
        Keycode::A => Some(KonamiStep::A),
        _ => None,
    }
}

/// A pad-driven menu intent's Konami step — the d-pad for the directions,
/// East/B and South/A (the menu's Back/Confirm) for the finish.
fn konami_nav_step(nav: MenuNav) -> Option<KonamiStep> {
    match nav {
        MenuNav::Up => Some(KonamiStep::Up),
        MenuNav::Down => Some(KonamiStep::Down),
        MenuNav::Left => Some(KonamiStep::Left),
        MenuNav::Right => Some(KonamiStep::Right),
        MenuNav::Back => Some(KonamiStep::B),
        MenuNav::Confirm => Some(KonamiStep::A),
        MenuNav::Start
        | MenuNav::X
        | MenuNav::Y
        | MenuNav::Select
        | MenuNav::TabPrev
        | MenuNav::TabNext
        | MenuNav::PageUp
        | MenuNav::PageDown
        | MenuNav::Home
        | MenuNav::End => None,
    }
}

/// Feed one press into the in-progress Konami sequence — a free function
/// over just the progress index, so `poll_menu` can call it while the event
/// pump / open pads still borrow parts of `self`.
fn konami_feed(progress: &mut usize, step: KonamiStep) -> KonamiFeed {
    if step == KONAMI[*progress] {
        *progress += 1;
        if *progress == KONAMI.len() {
            *progress = 0;
            return KonamiFeed::Completed;
        }
        return KonamiFeed::Advanced;
    }
    *progress = if step == KONAMI[0] { 1 } else { 0 };
    KonamiFeed::Mismatch
}

impl Platform {
    pub fn new() -> Result<Self, PlatformError> {
        // Fullscreen sem os Spaces do macOS: a transição nativa de zoom lia
        // como "abre de um tamanho e dá uma aumentada" — com Spaces fora, a
        // janela cobre a tela na hora, sem animação. Vale para janelas
        // criadas depois do hint (o init abaixo).
        sdl3::hint::set("SDL_VIDEO_MAC_FULLSCREEN_SPACES", "0");
        // Renderer de hardware por padrão, na ordem do caminho provado de
        // cada plataforma: `gpu` é o 2D do SDL sobre SDL_GPU (Metal no
        // macOS, D3D12 no Windows). No LINUX o OpenGL vem primeiro — no
        // gamescope do Steam Deck (modo de jogo) o XWayland/GLX é o caminho
        // batido de todo emulador, e o SDL_GPU/Vulkan ali é o suspeito do
        // loop de apresentação desabar (o jogo roda à velocidade do tick da
        // UI — ver o vigia de câmera lenta no runner). `software` fecha a
        // lista para o app nunca deixar de abrir: o SDL tenta os nomes na
        // ordem e, se NENHUM subir, a criação do renderer falha. Prioridade
        // DEFAULT: um SDL_RENDER_DRIVER no ambiente (ex.: opções de
        // lançamento do Steam) vence este valor.
        let render_drivers = if cfg!(target_os = "macos") {
            // macOS: OpenGL na frente também — o caminho SDL_GPU/Metal
            // travou dentro do update da textura do jogo (main thread em
            // memmove no driver, processo imortal em TX) no Mac de
            // desenvolvimento, e o GL 4.1 dá conta sobrando do gabinete 2D.
            "opengl,opengles2,gpu,software"
        } else if cfg!(target_os = "linux") {
            "opengl,opengles2,gpu,software"
        } else {
            "gpu,opengl,opengles2,software"
        };
        sdl3::hint::set("SDL_RENDER_DRIVER", render_drivers);
        // Vsync FORA, explícito: o ritmo do jogo é o tick do loop de UI (um
        // Run do core por tick, `pace_frame` a 60 Hz) — um `present`
        // bloqueando em FIFO derruba o tick à metade e o jogo vai em câmera
        // lenta com o áudio engasgando. O loop tem pacing próprio; o
        // swapchain não precisa segurar ninguém (GL: swap interval 0 — já
        // era o default sem hint; GPU: MAILBOX→IMMEDIATE, só FIFO se não
        // houver outro). Um SDL_RENDER_VSYNC no ambiente vence.
        sdl3::hint::set("SDL_RENDER_VSYNC", "0");
        // O SDL, por padrão, impede o descanso de tela enquanto o app está
        // aberto — horas na tela ociosa com a tela acesa (o painel é a maior
        // conta de energia do Steam Deck). Aqui ele fica LIBERADO e o app só
        // o segura quando precisa (jogo correndo ou input recente, ver
        // `update_screensaver`).
        sdl3::hint::set("SDL_VIDEO_ALLOW_SCREENSAVER", "1");
        // LINUX: vídeo x11 sempre (XWayland no Plasma e no gamescope). O
        // caminho wayland do SDL apresentou mal no gaming mode do Deck — o
        // loop interno segue nominal e a exibição desaba — e a tentativa de
        // detectar o gamescope por env não é confiável (o SteamOS não
        // garante GAMESCOPE_WAYLAND_DISPLAY para o app). XWayland é o
        // caminho batido de todo emulador Steam, dentro e fora do modo de
        // jogo. Um SDL_VIDEODRIVER no ambiente vence (prioridade DEFAULT).
        if cfg!(target_os = "linux") {
            sdl3::hint::set("SDL_VIDEO_DRIVER", "x11");
        }
        let sdl = sdl3::init()?;
        let video_subsystem = sdl.video()?;
        let audio_subsystem = sdl.audio()?;
        let gamepad_subsystem = sdl.gamepad()?;
        let event_pump = sdl.event_pump()?;
        let mut me = Self {
            sdl,
            video_subsystem,
            audio_subsystem,
            event_pump,
            chord: padnav::Chord::default(),
            last_input_pad: false,
            game_engaged: None,
            game_order: Vec::new(),
            last_activity: Instant::now(),
            window_hidden: false,
            playing: false,
            // O SDL parte bloqueando (o hint abaixo libera o padrão).
            screensaver_blocked: true,
            gamepad_subsystem,
            gamepads: Vec::new(),
            seen_ids: Vec::new(),
            devices_pending: false,
            menu_prev: [false; MENU_PAD_MAP.len()],
            trigger_prev: [false; 2],
            menu_pointer: None,
            debug_pointer: None,
            pad_maps: std::array::from_fn(|_| PadMap::defaults()),
            triggers_down: Vec::new(),
            konami_watch: false,
            konami_step: 0,
            scheduled_clicks: Vec::new(),
            scheduled_keys: Vec::new(),
        };
        me.sync_gamepads();
        Ok(me)
    }

    /// (Re)open the connected gamepads (up to `MAX_PORTS`), keeping every pad
    /// that's already open: `SDL_OpenGamepad` runs on the main thread (IOKit/
    /// GCController binding, easily tens of ms), so a USB controller whose
    /// connection flaps must not reopen the *stable* pads — each reopen lands
    /// right in the UI's frame budget and reads as stutter. Ports follow SDL's
    /// enumeration order, same as before.
    fn sync_gamepads(&mut self) {
        let Ok(ids) = self.gamepad_subsystem.gamepads() else {
            return;
        };
        self.seen_ids = ids.clone();
        self.seen_ids.sort_unstable();
        let ids = match &mut self.game_engaged {
            Some(engaged) => reorder_for_game(&mut self.game_order, engaged, &ids),
            None => ids,
        };
        let mut leftovers = std::mem::take(&mut self.gamepads);
        let mut gamepads = Vec::with_capacity(leftovers.len());
        for id in ids.into_iter().take(input::MAX_PORTS) {
            if let Some(pos) = leftovers.iter().position(|(pid, _)| *pid == id) {
                gamepads.push(leftovers.swap_remove(pos));
            } else if let Ok(pad) = self.gamepad_subsystem.open(id) {
                log::info!(
                    "gamepad port {}: {}",
                    gamepads.len(),
                    pad.name().unwrap_or_default()
                );
                gamepads.push((id, pad));
            }
        }
        // Whatever `leftovers` still holds was unplugged; dropping it closes
        // the pads.
        self.gamepads = gamepads;
    }

    /// Liga/desliga o modo "partida em curso" da ordem dos controles. Dentro
    /// dele, um controle que cai e volta (com id novo) reocupa a SUA porta, e
    /// um 3º pad entra na fila em vez de roubar a vaga de quem caiu — numa
    /// partida a dois, o Bluetooth que dormiu não troca mais P1 por P2.
    pub fn set_game_session(&mut self, on: bool) {
        self.game_order = if on {
            let mut order: Vec<JoystickId> = self.gamepads.iter().map(|(id, _)| *id).collect();
            if let Ok(all) = self.gamepad_subsystem.gamepads() {
                for id in all {
                    if !order.contains(&id) {
                        order.push(id);
                    }
                }
            }
            order
        } else {
            Vec::new()
        };
        self.game_engaged = on.then(|| self.gamepads.iter().map(|(id, _)| *id).collect());
    }

    /// Resolve a pending hotplug: only when the connected-id set actually
    /// differs from the last sync does anything reopen. A flap that comes and
    /// goes between two frames (or removes and re-adds before the next poll
    /// sees both events) collapses into a no-op; a real change syncs once.
    fn refresh_gamepads_if_changed(&mut self) {
        if !self.devices_pending {
            return;
        }
        self.devices_pending = false;
        let Ok(ids) = self.gamepad_subsystem.gamepads() else {
            return;
        };
        let mut now = ids;
        now.sort_unstable();
        if now != self.seen_ids {
            self.sync_gamepads();
        }
    }

    /// The one window: a dark cabinet with the screen recessed into it. Both the
    /// game and the selector draw into that screen area; nothing recreates it.
    pub fn create_cabinet(
        &self,
        title: &str,
        width: u32,
        height: u32,
        fullscreen: bool,
    ) -> Result<Cabinet, PlatformError> {
        Cabinet::new(
            &self.video_subsystem,
            &self.audio_subsystem,
            title,
            width,
            height,
            fullscreen,
        )
    }

    /// Testing hook (example harnesses): push a synthetic left-button
    /// down+up at window coordinates into the event queue, indistinguishable
    /// from a real click to `poll`/`poll_menu`.
    pub fn push_synthetic_click(&self, x: i32, y: i32) {
        for down in [true, false] {
            let ev = if down {
                Event::MouseButtonDown {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x: x as f32,
                    y: y as f32,
                }
            } else {
                Event::MouseButtonUp {
                    timestamp: 0,
                    window_id: 0,
                    which: 0,
                    mouse_btn: MouseButton::Left,
                    clicks: 1,
                    x: x as f32,
                    y: y as f32,
                }
            };
            let _ = self.sdl.event().expect("event subsystem").push_event(ev);
        }
    }

    /// Testing hook, `push_synthetic_click`'s scheduled variant: registers a
    /// left click at window coordinates to be pushed `delay` from now — the
    /// due ones fire at the top of the next `poll`/`poll_menu` (same thread;
    /// the SDL context can't cross threads). Lets example harnesses drive
    /// menus that are already inside their own loop.
    pub fn push_synthetic_click_later(&mut self, x: i32, y: i32, delay: Duration) {
        self.scheduled_clicks.push((Instant::now() + delay, x, y));
    }

    /// O mesmo para uma tecla, pelo nome do SDL.
    pub fn push_synthetic_key_later(&mut self, name: &str, delay: Duration) {
        let key = sdl3::keyboard::Keycode::from_name(name);
        self.scheduled_keys
            .extend(key.map(|k| (Instant::now() + delay, k)));
    }

    /// Dispara os cliques e as teclas agendados que já venceram.
    fn fire_due_clicks(&mut self) {
        let now = Instant::now();
        for (at, k) in &self.scheduled_keys {
            if *at <= now {
                let ev = Event::KeyDown {
                    timestamp: 0,
                    window_id: 0,
                    keycode: Some(*k),
                    scancode: Some(sdl3::keyboard::Scancode::Unknown),
                    keymod: sdl3::keyboard::Mod::empty(),
                    repeat: false,
                    which: 0,
                    raw: 0,
                };
                let _ = self.sdl.event().expect("event subsystem").push_event(ev);
            }
        }
        self.scheduled_keys.retain(|(at, _)| *at > now);
        let due: Vec<_> = self
            .scheduled_clicks
            .iter()
            .filter(|(at, _, _)| *at <= now)
            .map(|(_, x, y)| (*x, *y))
            .collect();
        self.scheduled_clicks.retain(|(at, _, _)| *at > now);
        for (x, y) in due {
            self.push_synthetic_click(x, y);
        }
    }

    /// Drain events for a menu screen: mouse click, mouse wheel (-> `Up`/
    /// `Down`), and gamepad d-pad/buttons (rising edge only, `MENU_PAD_MAP`)
    /// always feed `nav`. In `CaptureKey` mode only, a keydown is captured
    /// raw instead — see [`MenuMode`].
    /// O último input foi de controle (e não de teclado/mouse)? O anel de
    /// foco e a legenda de botões só aparecem para quem usa o controle.
    pub fn last_input_was_pad(&self) -> bool {
        self.last_input_pad
    }

    /// Há quanto tempo o jogador não mexe em nada (teclado, mouse, toque ou
    /// botão). As telas paradas usam isto para cair para meio quadro — a
    /// bateria do Steam Deck agradece.
    pub fn idle_for(&self) -> Duration {
        self.last_activity.elapsed()
    }

    /// Os botões de menu segurados AGORA contam como já vistos: a próxima
    /// tela só reage a um aperto novo (o aviso de jogo que falhou abre com
    /// o A ainda apertado do jogo).
    pub fn prime_menu_edges(&mut self) {
        let pad = self.gamepads.first().map(|(_, p)| p);
        for (i, (btn, _)) in MENU_PAD_MAP.iter().enumerate() {
            self.menu_prev[i] = pad.is_some_and(|p| menu_held(p, *btn));
        }
    }

    /// Os apertos novos do controle desde a última chamada, para os menus
    /// abertos por cima do jogo — o [`Platform::poll`] do jogo só entrega o
    /// estado dos botões.
    pub fn pad_nav(&mut self) -> Vec<MenuNav> {
        let pad = self.gamepads.first().map(|(_, p)| p);
        let mut out = Vec::new();
        for (i, (btn, nav)) in MENU_PAD_MAP.iter().enumerate() {
            let down = pad.is_some_and(|p| menu_held(p, *btn));
            if down && !self.menu_prev[i] {
                out.push(*nav);
            }
            self.menu_prev[i] = down;
        }
        out
    }

    /// Nenhum botão de menu está apertado. O analógico não conta: inclinado
    /// na volta ao jogo, ele não pode segurar os botões.
    pub fn pad_released(&self) -> bool {
        let pad = self.gamepads.first().map(|(_, p)| p);
        !pad.is_some_and(|p| MENU_PAD_MAP.iter().any(|(btn, _)| p.button(*btn)))
    }

    /// A janela está minimizada/escondida: ninguém vê o que se desenha.
    pub fn window_hidden(&self) -> bool {
        self.window_hidden
    }

    /// O jogo está correndo (ligado, sem pausa nem menu): enquanto `true`
    /// o descanso de tela fica bloqueado — botões de controle não contam
    /// como atividade para o sistema em vários desktops Linux.
    pub fn set_playing(&mut self, on: bool) {
        self.playing = on;
        self.update_screensaver();
    }

    /// Bloqueia o descanso de tela só com jogo correndo ou input recente.
    /// Parado num menu, a tela pode apagar. Só chama o SDL quando o estado
    /// muda.
    fn update_screensaver(&mut self) {
        const NAV_GRACE: Duration = Duration::from_secs(120);
        let block = self.playing || self.idle_for() < NAV_GRACE;
        if block == self.screensaver_blocked {
            return;
        }
        self.screensaver_blocked = block;
        let r = if block {
            self.video_subsystem.disable_screen_saver()
        } else {
            self.video_subsystem.enable_screen_saver()
        };
        if let Err(e) = r {
            log::warn!("descanso de tela: {e}");
        }
    }

    pub fn poll_menu(&mut self, mode: MenuMode) -> MenuInput {
        use sdl3::keyboard::Keycode;
        self.fire_due_clicks();
        let _span = TraceSpan::new("poll_menu");
        self.update_screensaver();
        let mut out = MenuInput::default();
        for event in self.event_pump.poll_iter() {
            if is_player_input(&event) {
                self.last_activity = Instant::now();
            }
            match &event {
                Event::KeyDown { .. } | Event::TextInput { .. } | Event::MouseButtonDown { .. } => {
                    self.last_input_pad = false
                }
                Event::GamepadButtonDown { .. } => self.last_input_pad = true,
                _ => {}
            }
            if let Some(hidden) = window_hidden_change(&event) {
                self.window_hidden = hidden;
            }
            if let Some(pos) = left_click_at(&event) {
                out.click = Some(pos);
                continue;
            }
            if let Some(pos) = right_click_at(&event) {
                out.right_click = Some(pos);
                continue;
            }
            match event {
                Event::Quit { .. } => {
                    log::warn!("SDL: evento Quit recebido");
                    out.quit = true
                }
                Event::GamepadAdded { .. } | Event::GamepadRemoved { .. } => {
                    self.devices_pending = true
                }
                Event::MouseWheel { y, .. } => {
                    if y > 0.0 {
                        out.nav.push(MenuNav::Up);
                    } else if y < 0.0 {
                        out.nav.push(MenuNav::Down);
                    }
                }
                Event::KeyDown {
                    keycode: Some(k),
                    repeat,
                    ..
                } if mode == MenuMode::CaptureKey => {
                    if repeat {
                        continue;
                    }
                    if k == Keycode::Escape {
                        out.capture_cancelled = true;
                    } else if out.captured_key.is_none() {
                        out.captured_key = Some(k.name());
                    }
                }
                Event::GamepadButtonDown { button, which, .. } if mode == MenuMode::CaptureKey => {
                    out.captured_pad = Some(PadInput::Button(button));
                    out.captured_pad_port = self.gamepads.iter().position(|(id, _)| *id == which);
                }
                Event::GamepadAxisMotion {
                    which, axis, value, ..
                } if matches!(axis, Axis::TriggerLeft | Axis::TriggerRight) => {
                    let key = (which, axis);
                    let was = self.triggers_down.contains(&key);
                    self.triggers_down.retain(|k| *k != key);
                    if value >= TRIGGER {
                        self.triggers_down.push(key);
                    }
                    if value >= TRIGGER && !was && mode == MenuMode::CaptureKey {
                        out.captured_pad = Some(match axis {
                            Axis::TriggerLeft => PadInput::LeftTrigger,
                            _ => PadInput::RightTrigger,
                        });
                        out.captured_pad_port =
                            self.gamepads.iter().position(|(id, _)| *id == which);
                    }
                }
                // Nav mode normally ignores the keyboard entirely (no
                // keyboard shortcuts) — the one exception is the Konami
                // watcher: while the idle screen has it on, arrows + B/A
                // feed the secret sequence and nothing else.
                Event::KeyDown {
                    keycode: Some(k),
                    repeat: false,
                    ..
                } if mode == MenuMode::Nav && self.konami_watch => {
                    if let Some(step) = konami_key_step(k) {
                        if matches!(
                            konami_feed(&mut self.konami_step, step),
                            KonamiFeed::Completed
                        ) {
                            out.konami = true;
                        }
                    }
                }
                _ => {}
            }
        }
        self.refresh_gamepads_if_changed();
        // Gamepad: rising edges only.
        let pad = self.gamepads.first().map(|(_, pad)| pad);
        for (i, (btn, nav)) in MENU_PAD_MAP.iter().enumerate() {
            let down = pad.is_some_and(|p| menu_held(p, *btn));
            if down && !self.menu_prev[i] {
                // The pad's Konami steps ride the same buttons the menus use:
                // the d-pad is inert on the idle screen, but the closing B/A
                // are Back/Confirm there — quit the app / open the shelf. So
                // once the arrow run is matched, those two presses feed the
                // sequence AND are swallowed; anywhere short of that they
                // pass through untouched.
                let mut swallow = false;
                if self.konami_watch {
                    if let Some(step) = konami_nav_step(*nav) {
                        let closing = matches!(step, KonamiStep::B | KonamiStep::A);
                        match konami_feed(&mut self.konami_step, step) {
                            KonamiFeed::Completed => {
                                out.konami = true;
                                swallow = closing;
                            }
                            // "Advanced" with a closing step is exactly the
                            // B at position 8 (B only matches there) — the
                            // one Back press that must not quit the app.
                            KonamiFeed::Advanced => swallow = closing,
                            KonamiFeed::Mismatch => {}
                        }
                    }
                }
                if !swallow {
                    out.nav.push(*nav);
                }
            }
            self.menu_prev[i] = down;
            if down {
                self.last_activity = Instant::now();
            }
        }
        let axes = [
            (sdl3::gamepad::Axis::TriggerLeft, MenuNav::TabPrev),
            (sdl3::gamepad::Axis::TriggerRight, MenuNav::TabNext),
        ];
        for ((axis, nav), prev) in axes.into_iter().zip(&mut self.trigger_prev) {
            let down = pad.is_some_and(|p| p.axis(axis) >= TRIGGER);
            if down && !*prev {
                out.nav.push(nav);
            }
            *prev = down;
        }
        // A posição do cursor é estado contínuo (o hover da estante lê a
        // cada frame), não evento — e o override headless tem precedência.
        let ms = self.event_pump.mouse_state();
        self.menu_pointer = Some((ms.x() as i32, ms.y() as i32));
        out.pointer = self.debug_pointer.or(self.menu_pointer);
        out
    }

    /// Testing hook: força a posição do cursor que o [`MenuInput`] reporta
    /// (o caminho headless não tem mouse de verdade). `None` volta ao real.
    #[doc(hidden)]
    pub fn debug_set_pointer(&mut self, pos: Option<(i32, i32)>) {
        self.debug_pointer = pos;
    }

    /// Turn on OS text composition (IME, dead keys, the works) for `cab`'s
    /// window — call before the first `poll_text_entry` of a writing session
    /// (plan revision: the pause book's free-text note is the one deliberate
    /// keyboard-typing exception to "mouse/gamepad only").
    pub fn start_text_input(&self, cab: &Cabinet) {
        self.video_subsystem.text_input().start(cab.window());
    }

    /// Turn text composition back off — call once the draft is saved or
    /// cancelled, so a stray keypress elsewhere doesn't get eaten as text.
    pub fn stop_text_input(&self, cab: &Cabinet) {
        self.video_subsystem.text_input().stop(cab.window());
    }

    /// Drain events while writing free text: composed text (`Event::
    /// TextInput`, which handles layout/IME properly — no hand-rolled
    /// shift/keycode mapping), Backspace, Return (commit), Escape (cancel),
    /// a click (to hit "Salvar"/"Cancelar" or click away) and the field
    /// copy/paste shortcuts (⌘C/⌘V on macOS, Ctrl elsewhere — the one
    /// thing TextInput events don't carry). Nothing else is read —
    /// gameplay input stays untouched while a note is open.
    pub fn poll_text_entry(&mut self) -> TextEntryInput {
        use sdl3::keyboard::{Keycode, Mod};
        let _span = TraceSpan::new("poll_text_entry");
        self.update_screensaver();
        let mut out = TextEntryInput::default();
        for event in self.event_pump.poll_iter() {
            if is_player_input(&event) {
                self.last_activity = Instant::now();
            }
            match &event {
                Event::KeyDown { .. } | Event::TextInput { .. } | Event::MouseButtonDown { .. } => {
                    self.last_input_pad = false
                }
                Event::GamepadButtonDown { .. } => self.last_input_pad = true,
                _ => {}
            }
            if let Some(hidden) = window_hidden_change(&event) {
                self.window_hidden = hidden;
            }
            if let Some(pos) = left_click_at(&event) {
                out.click = Some(pos);
                continue;
            }
            // Botão direito enquanto digita: colar — o mesmo `paste` do
            // atalho de teclado, sem tirar a mão do mouse.
            if matches!(
                event,
                Event::MouseButtonDown {
                    mouse_btn: MouseButton::Right,
                    ..
                }
            ) {
                out.paste = clipboard_paste(&self.video_subsystem);
                continue;
            }
            match event {
                Event::Quit { .. } => {
                    log::warn!("SDL: evento Quit recebido");
                    out.quit = true
                }
                Event::TextInput { text, .. } => out.typed.push_str(&text),
                // Hotplug durante a digitação não é lido aqui, mas o evento
                // seria engolido (e o controle ficaria morto até o próximo
                // flap) — marca para o sync resolver antes do próximo frame.
                Event::GamepadAdded { .. } | Event::GamepadRemoved { .. } => {
                    self.devices_pending = true
                }
                Event::KeyDown {
                    keycode: Some(k),
                    keymod,
                    repeat: false,
                    ..
                } => {
                    let shortcut = keymod
                        .intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
                    if shortcut {
                        match k {
                            Keycode::C => out.copy = true,
                            Keycode::V => out.paste = clipboard_paste(&self.video_subsystem),
                            _ => {}
                        }
                    }
                    match k {
                        Keycode::Backspace => out.backspace = true,
                        Keycode::Return | Keycode::KpEnter => out.commit = true,
                        Keycode::Escape => out.cancel = true,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        self.refresh_gamepads_if_changed();
        out.pad = self.pad_nav();
        out.commit |= out.pad.contains(&MenuNav::Start);
        out.cancel |= out.pad.contains(&MenuNav::Back);
        out
    }

    /// Copy `text` to the OS clipboard — the text fields' Cmd/Ctrl+C. The
    /// drafts have no selection, so it's always the whole field. `false`
    /// when the OS refuses; there's nothing better to do than ignore it.
    pub fn set_clipboard_text(&self, text: &str) -> bool {
        self.video_subsystem
            .clipboard()
            .set_clipboard_text(text)
            .is_ok()
    }

    /// The clipboard's text, sanitized for a single-line field — what a
    /// text field pastes (right-clicking a closed field opens it already
    /// pasting). `None` when the clipboard can't be read or has nothing
    /// left worth pasting.
    pub fn paste_from_clipboard(&self) -> Option<String> {
        clipboard_paste(&self.video_subsystem)
    }

    pub fn open_audio(&self, sample_rate: u32) -> Result<AudioOut, PlatformError> {
        AudioOut::new(&self.audio_subsystem, sample_rate)
    }

    pub fn new_input(&self) -> Input {
        Input::new()
    }

    /// Quantos gamepads físicos estão conectados agora (o primeiro alimenta
    /// a entrada 1 do console, o segundo a 2 — ver `Input`).
    pub fn gamepad_count(&self) -> usize {
        self.gamepads.len()
    }

    /// Vibra o gamepad da entrada com os motores do core (forte/fraco,
    /// 0..65535) — a ponte da interface de rumble do libretro. Sem pad na
    /// entrada, é no-op (o teclado não treme).
    pub fn rumble_pad(&mut self, port: usize, strong: u16, weak: u16) {
        if let Some((_, pad)) = self.gamepads.get_mut(port) {
            let _ = pad.set_rumble(strong, weak, 150);
        }
    }

    /// Drain the event queue, update `input` via `keymap` (gameplay D-pad/
    /// buttons only — every console/UI command is mouse-only now, reported
    /// as [`UiEvent::Click`] for the caller to resolve via
    /// `Cabinet::hit_panel_button`), and return the click plus an OS close
    /// request ([`UiEvent::CloseRequested`]), if either happened this frame.
    pub fn poll(&mut self, input: &mut Input, keymap: &KeyMap) -> Vec<UiEvent> {
        let _span = TraceSpan::new("poll");
        self.update_screensaver();
        let mut out = Vec::new();
        for event in self.event_pump.poll_iter() {
            if is_player_input(&event) {
                self.last_activity = Instant::now();
            }
            match &event {
                Event::KeyDown { .. } | Event::TextInput { .. } | Event::MouseButtonDown { .. } => {
                    self.last_input_pad = false
                }
                Event::GamepadButtonDown { .. } => self.last_input_pad = true,
                _ => {}
            }
            if let Some(hidden) = window_hidden_change(&event) {
                self.window_hidden = hidden;
            }
            if let Some((x, y)) = left_click_at(&event) {
                out.push(UiEvent::Click(x, y));
                continue;
            }
            if let Some((x, y)) = mouse_up_at(&event) {
                out.push(UiEvent::MouseUp(x, y));
                continue;
            }
            if let Event::MouseMotion { x, y, .. } = &event {
                out.push(UiEvent::MouseMove(*x as i32, *y as i32));
                continue;
            }
            match event {
                Event::Quit { .. } => out.push(UiEvent::CloseRequested),
                Event::GamepadAdded { .. } | Event::GamepadRemoved { .. } => {
                    self.devices_pending = true
                }
                Event::KeyDown {
                    keycode: Some(k),
                    repeat: false,
                    ..
                } => {
                    if let Some(b) = keymap.pad_for(k) {
                        input.set_key(b, true);
                    }
                }
                Event::KeyUp {
                    keycode: Some(k), ..
                } => {
                    if let Some(b) = keymap.pad_for(k) {
                        input.set_key(b, false);
                    }
                }
                _ => {}
            }
        }
        self.refresh_gamepads_if_changed();
        self.sample_gamepads(input);
        // Select+Start segurados no mesmo controle abrem o Menu do jogo. O
        // jogo não vê os dois botões enquanto o acorde dura.
        let held = |p: &Gamepad| (p.button(PadBtn::Back), p.button(PadBtn::Start));
        let pads = || self.gamepads.iter().map(|(_, p)| held(p));
        let (both, any) = (pads().any(|(a, b)| a && b), pads().any(|(a, b)| a || b));
        let chord = self.chord.update(both, any, Instant::now());
        if chord.fire {
            out.push(UiEvent::OpenGameMenu);
        }
        if chord.swallow {
            for port in 0..MAX_PORTS {
                input.set_pad(port, PadButton::Select, false);
                input.set_pad(port, PadButton::Start, false);
            }
        }
        out
    }

    /// Troca o mapa do controle de uma entrada; vale do próximo `poll` em
    /// diante.
    pub fn set_pad_map(&mut self, port: usize, map: PadMap) {
        if let Some(m) = self.pad_maps.get_mut(port) {
            *m = map;
        }
    }

    /// Os controles ligados agora, na ordem das entradas.
    pub fn gamepad_slots(&self) -> Vec<GamepadInfo> {
        use sdl3::gamepad::GamepadType as T;
        let info = |(_, pad): &(JoystickId, Gamepad)| GamepadInfo {
            name: pad.name().unwrap_or_default(),
            family: match pad.r#type() {
                T::Xbox360 | T::XboxOne => PadFamily::Xbox,
                T::PS3 | T::PS4 | T::PS5 => PadFamily::PlayStation,
                T::NintendoSwitchPro
                | T::NintendoSwitchJoyconLeft
                | T::NintendoSwitchJoyconRight
                | T::NintendoSwitchJoyconPair => PadFamily::Nintendo,
                _ => PadFamily::Generic,
            },
        };
        self.gamepads.iter().take(MAX_PORTS).map(info).collect()
    }

    /// Se o controle da entrada `port` está com `input` apertado agora.
    pub fn pad_input_held(&self, port: usize, input: PadInput) -> bool {
        let pad = self.gamepads.get(port);
        pad.is_some_and(|(_, pad)| pad_held(pad, input))
    }

    /// Os botões do console apertados agora, lidos direto dos aparelhos:
    /// `[0]` o teclado, `[1 + n]` o controle da entrada `n` — o teste ao vivo
    /// da tela de controles.
    pub fn live_buttons(&self, keymap: &KeyMap) -> [[bool; 14]; 1 + MAX_PORTS] {
        use sdl3::keyboard::Scancode;
        let mut out = [[false; 14]; 1 + MAX_PORTS];
        let keys = self.event_pump.keyboard_state();
        for &(key, b) in keymap.pairs() {
            // SAFETY: `SDL_GetScancodeFromKey` aceita o modstate nulo.
            if let Some(code) = unsafe { Scancode::from_keycode(key, std::ptr::null_mut()) } {
                out[0][b as usize] |= keys.is_scancode_pressed(code);
            }
        }
        for (port, (_, pad)) in self.gamepads.iter().take(MAX_PORTS).enumerate() {
            for &(input, b) in self.pad_maps[port].pairs() {
                out[1 + port][b as usize] |= pad_held(pad, input);
            }
        }
        out
    }

    /// Turn the Konami code watcher on/off (the app's idle screen turns it on
    /// for as long as it runs; every other screen leaves it off). Turning it
    /// on (re)starts the sequence from zero.
    pub fn set_konami_watch(&mut self, on: bool) {
        self.konami_watch = on;
        self.konami_step = 0;
    }

    fn sample_gamepads(&self, input: &mut Input) {
        input.clear_pads();
        for (port, (_, pad)) in self.gamepads.iter().take(MAX_PORTS).enumerate() {
            for &(from, to) in self.pad_maps[port].pairs() {
                if pad_held(pad, from) {
                    input.set_pad(port, to, true);
                }
            }
            // Os analógicos vêm direto dos eixos, com uma zona morta de ~12%
            // para absorver a folga.
            const DEADZONE: i32 = 4000;
            let stick = |axis: Axis| -> i16 {
                let raw = pad.axis(axis) as i32;
                if raw.abs() < DEADZONE {
                    0
                } else {
                    raw as i16
                }
            };
            input.set_stick(port, 0, stick(Axis::LeftX), stick(Axis::LeftY));
            input.set_stick(port, 1, stick(Axis::RightX), stick(Axis::RightY));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{konami_feed, konami_nav_step, sanitize_paste, KonamiFeed, KonamiStep, MenuNav};

    #[test]
    fn sanitize_paste_drops_control_chars_and_keeps_the_rest() {
        assert_eq!(sanitize_paste("abc123-_."), "abc123-_.");
        // A token copied from the browser usually comes with a newline.
        assert_eq!(sanitize_paste("tok3n\n"), "tok3n");
        assert_eq!(sanitize_paste("li\nne\rtab\there"), "linetabhere");
        assert_eq!(sanitize_paste("são çedilha ✨"), "são çedilha ✨");
        assert_eq!(sanitize_paste("\n\r\t"), "");
    }

    /// Feed a whole sequence, returning what the last press did.
    fn feed_all(progress: &mut usize, steps: &[KonamiStep]) -> KonamiFeed {
        let mut last = KonamiFeed::Mismatch;
        for &s in steps {
            last = konami_feed(progress, s);
        }
        last
    }

    use KonamiStep::{Down, Left, Right, Up, A, B};

    #[test]
    fn konami_completes_on_the_exact_sequence() {
        let mut p = 0;
        assert_eq!(
            feed_all(
                &mut p,
                &[Up, Up, Down, Down, Left, Right, Left, Right, B, A]
            ),
            KonamiFeed::Completed
        );
    }

    #[test]
    fn konami_a_wrong_step_kills_the_run() {
        let mut p = 0;
        // Almost there, then a stray Down on the Left run.
        assert_eq!(
            feed_all(
                &mut p,
                &[Up, Up, Down, Down, Left, Right, Left, Right, B, B]
            ),
            KonamiFeed::Mismatch
        );
        // And the dead run doesn't finish on a lucky A.
        assert_ne!(
            feed_all(&mut p, &[A]),
            KonamiFeed::Completed,
            "progress reset to 0; a lone A is nothing"
        );
    }

    #[test]
    fn konami_completion_restarts_from_zero() {
        let mut p = 0;
        assert_eq!(
            feed_all(
                &mut p,
                &[Up, Up, Down, Down, Left, Right, Left, Right, B, A]
            ),
            KonamiFeed::Completed
        );
        // Holding Up (one press after a completed code) only re-arms step 1.
        assert_eq!(konami_feed(&mut p, Up), KonamiFeed::Advanced);
        assert_eq!(p, 1);
    }

    #[test]
    fn konami_up_reuses_the_tail_of_a_broken_run() {
        let mut p = 0;
        // Up Up Up: the third Up breaks the run but itself restarts it
        // (the code begins with Up), so only one fresh press is lost.
        assert_eq!(
            feed_all(&mut p, &[Up, Up, Up]),
            KonamiFeed::Mismatch,
            "the third Up is a mismatch"
        );
        assert_eq!(p, 1, "…but it left the run armed at step 1");
        assert_eq!(
            feed_all(&mut p, &[Up, Down, Down, Left, Right, Left, Right, B, A]),
            KonamiFeed::Completed
        );
    }

    #[test]
    fn konami_pad_map_sends_the_finishing_buttons() {
        // On the pad the code ends in East then South — the menu's Back and
        // Confirm — which is exactly why those two presses need swallowing
        // while the run is live.
        assert_eq!(konami_nav_step(MenuNav::Back), Some(B));
        assert_eq!(konami_nav_step(MenuNav::Confirm), Some(A));
        assert_eq!(konami_nav_step(MenuNav::PageUp), None);
    }
}

#[cfg(test)]
mod port_order_tests {
    use super::reorder_for_game;
    use sdl3::joystick::JoystickId;

    fn ids(v: &[u32]) -> Vec<JoystickId> {
        v.iter().map(|&n| JoystickId::new(n)).collect()
    }

    #[test]
    fn replugged_pad_takes_back_its_port() {
        // Partida a dois: P1 = 1, P2 = 2, os dois já jogaram.
        let mut order = ids(&[1, 2]);
        let mut engaged = ids(&[1, 2]);
        // P1 cai: P2 é o único presente (temporariamente na porta 0).
        assert_eq!(
            reorder_for_game(&mut order, &mut engaged, &ids(&[2])),
            ids(&[2])
        );
        // P1 volta com id novo (7) — e o SDL o lista DEPOIS do P2.
        let now = reorder_for_game(&mut order, &mut engaged, &ids(&[2, 7]));
        assert_eq!(now, ids(&[7, 2]), "o controle que voltou é P1 de novo");
        assert!(
            engaged.contains(&JoystickId::new(7)),
            "e herda o 'já jogou'"
        );
    }

    #[test]
    fn new_pad_without_vacancy_goes_last() {
        let mut order = ids(&[1]);
        let mut engaged = ids(&[1]);
        assert_eq!(
            reorder_for_game(&mut order, &mut engaged, &ids(&[3, 1])),
            ids(&[1, 3])
        );
        assert!(!engaged.contains(&JoystickId::new(3)));
    }
}
