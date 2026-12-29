//! The one window: a static dark cabinet with the screen recessed into it. Both
//! the running game and the selector draw into that screen area — the game as a
//! frame through a barrel-distorted CRT mesh, the selector as flat 2D (rects,
//! bitmap text, letterboxed images). The cabinet furniture (the chamfer ring
//! from the window edge down to the glass) is redrawn every frame so nothing
//! ever recreates the window. NTSC colour bleed is applied upstream
//! (`polystnx-ntsc`).

use crate::tr;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use noto_sans_mono_bitmap::{get_raster, FontWeight, RasterHeight};
use sdl3::pixels::{Color, FColor, PixelFormat as SdlFormat};
use sdl3::rect::Rect;
use sdl3::render::{
    BlendMode, ClippingRect, ScaleMode as SdlScaleMode, Texture, Vertex, WindowCanvas,
};
use sdl3::{AudioSubsystem, VideoSubsystem};

use crate::{audio::AudioOut, PlatformError};

mod audio;
mod chin;
mod chrome;
mod composite;
mod console;
mod geometry;
pub mod kit;
mod modal;
mod osk;
mod panel;
mod pause;
mod picture;
mod scenes;
mod setters;
mod shelf_scenes;
mod text;
mod tube;
mod tvset;
pub mod ui_font;
pub(crate) mod ui_shapes;
use self::chin::*;
use self::chrome::*;
use self::geometry::*;
use self::kit::GLASS_W;
use self::modal::draw_modal;
pub use self::osk::{Osk, OskOutcome, TextField};
use self::panel::*;
use self::pause::draw_pause_book;
pub use self::picture::Picture;
use self::text::*;
use self::tube::Tube;
pub use self::tube::{TvSound, TvSpeaker};
use self::tvset::*;
pub use self::tvset::{TvControl, TvPower};
use self::ui_font::Fonts;

/// CRT tube shape. `WARP` is how hard the edges bow (0 = flat); `VIGNETTE` is
/// how much the corners darken; `GRID` is the mesh resolution.
const CRT_WARP: f32 = 0.06;
const CRT_VIGNETTE: f32 = 0.22;
const CRT_GRID: usize = 32;

/// Cabinet around the tube. The screen is inset from the window by these
/// fractions (a bit more at the bottom for the "chin"); everything outside is
/// the cabinet face, chamfered down to a near-black recess at the screen edge.
const BEZEL_SIDE: f32 = 0.012;
const BEZEL_TOP: f32 = 0.050;
const BEZEL_CHIN: f32 = 0.085;
/// Cabinet face — dark warm-grey plastic. Reads as a surface, still far darker
/// than a lit game screen (plan §3.2).
const CABINET: (u8, u8, u8) = (40, 37, 33);
/// The lip right against the glass, in shadow.
const RECESS: (u8, u8, u8) = (4, 4, 5);
/// Reserved image-cache key for the side panel's logo art.
const PANEL_LOGO_IMG: u64 = u64::MAX - 1;
/// Reserved image-cache key for the panel's most-recent note thumbnail.
const PANEL_NOTE_IMG: u64 = u64::MAX - 2;
/// Reserved image-cache key for the pause book's right-hand page.
const PAUSE_THUMB_IMG: u64 = u64::MAX - 3;
/// Reserved image-cache key for the side panel's cartridge art.
const PANEL_CARTRIDGE_IMG: u64 = u64::MAX - 4;
/// Reserved image-cache key for the idle screen's console-brand logo (plan
/// revision — `assets/console.png`, set once via `Cabinet::set_console_logo`,
/// not per-game).
const PANEL_CONSOLE_LOGO_IMG: u64 = u64::MAX - 5;
/// O leitor de CD real (foto recortada) — o placeholder sob o disco.
pub const CD_READER_IMG: u64 = u64::MAX - 8;
/// O vidro da tampa de acrílico (reflexos pré-renderizados com gradiente).
pub const LID_GLASS_IMG: u64 = u64::MAX - 9;
/// A mesa do spindle (onde o CD assenta) — desenhada girando com o disco.
pub const CD_SEAT_IMG: u64 = u64::MAX - 10;
/// Os ícones dos saves do memory card escolhido: este id para o primeiro,
/// e um a menos por save (até 15).
const CARD_ICON_IMG: u64 = u64::MAX - 100;

/// The side panel: a column of plain widgets beside the tube during play —
/// not warped, drawn straight on the window (plan §2's presentation order,
/// §3.2). A fixed fraction of the window, clamped so it neither disappears on
/// a small window nor swallows a huge one.
const PANEL_FRAC: f32 = 0.28125;
const PANEL_MIN: u32 = 260;
const PANEL_MAX: u32 = 360;
/// O teto do painel em telas altas (ver `panel_rect`).
const PANEL_GROWN_MAX: u32 = 680;
/// Warm amber for the idle screen's core warning (plan revision) — reads as
/// "atenção" without shouting over the panel's own palette.
const PANEL_WARN: (u8, u8, u8) = (228, 180, 90);
/// The console's own brand name — the nameplate's default text before the
/// app calls `Cabinet::set_nameplate` with its own version appended, and
/// what the idle screen's panel falls back to in plain text when there's no
/// logo image loaded (`draw_panel`'s idle branch).
pub const BRAND: &str = "PolyStnX";

/// Glyph cell (Noto Sans Mono, anti-aliased, rasterized once at boot into an
/// atlas texture — see `build_font_atlas`), before scaling: 20px tall gives
/// noticeably bigger, smoother UI text than the old 8x8 bitmap font while
/// staying monospace, so every existing cell-based layout calculation below
/// keeps working unchanged.
const FONT_HEIGHT: RasterHeight = RasterHeight::Size20;
const FONT_WEIGHT: FontWeight = FontWeight::Regular;
/// Advance width and line height of one glyph cell, before scaling.
const GLYPH_W: u32 = 9;
const GLYPH_H: u32 = 20;
/// Atlas covers one contiguous Unicode range: printable Basic Latin through
/// Latin-1 Supplement (space through `ÿ`) — plain ASCII plus the accented
/// letters Portuguese needs (á, ã, ç, é, õ, ...), in one indexable block.
const GLYPH_FIRST: u32 = 0x20;
const GLYPH_LAST: u32 = 0xFF;
const GLYPH_COLS: u32 = GLYPH_LAST - GLYPH_FIRST + 1;

/// Pixel layout of a core framebuffer. Mirrors `polystnx_emulation::PixelFormat`
/// so the platform layer stays independent of the emulation crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb1555,
    Xrgb8888,
    Rgb565,
}

impl PixelFormat {
    fn sdl(self) -> SdlFormat {
        match self {
            PixelFormat::Rgb1555 => SdlFormat::XRGB1555,
            PixelFormat::Xrgb8888 => SdlFormat::XRGB8888,
            PixelFormat::Rgb565 => SdlFormat::RGB565,
        }
    }
    fn bytes_per_pixel(self) -> usize {
        match self {
            PixelFormat::Rgb1555 | PixelFormat::Rgb565 => 2,
            PixelFormat::Xrgb8888 => 4,
        }
    }
}

/// A borrowed core frame ready to upload.
pub struct FrameRef<'a> {
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub format: PixelFormat,
    pub pixels: &'a [u8],
}

/// O stream do leitor de CD: posição no loop embutido e volume corrente
/// (fade de entrada/saída em passos de tick).
struct CdNoise {
    stream: AudioOut,
    pos: usize,
    level: f32,
}

pub struct Cabinet {
    /// Streaming texture at the incoming frame's resolution (game path).
    src: Option<SrcTexture>,
    /// Cached CRT mesh; rebuilt only when the game rect resizes.
    mesh: Option<CrtMesh>,
    /// Cached cabinet mesh; rebuilt only when the window or screen rect changes.
    bezel: Option<BezelMesh>,
    /// Render target the selector draws its flat 2D into, then composited
    /// through the tube like a game frame.
    screen_tex: Option<SizedTex>,
    /// Small streaming texture for the signal-off snow.
    noise_tex: Option<SizedTex>,
    noise: Vec<u8>,
    /// When the static noise was last regenerated (and at what level) —
    /// `update_noise_tex` caps regeneration at ~30Hz.
    noise_stamp: Option<(std::time::Instant, f32)>,
    /// Ângulo do disco girando (graus) — avança por RELÓGIO, não por frame
    /// emulado: quando o core hesita (boot, troca BIOS→jogo, FMV pesada), o
    /// disco continua na velocidade certa em vez de congelar junto. Ao
    /// parar, fica no ângulo em que parou (o motor não "rebobina").
    spin: f32,
    /// Velocidade atual do giro (°/s) — rampa até 420 com o console ligado
    /// e tampa fechada, rampa até 0 quando não (inércia do motor).
    spin_speed: f32,
    /// Última marca de relógio usada pelo giro (para o delta de ângulo).
    spin_last: Option<Instant>,
    /// Mesh do caminho 2D (estante/config/idle-2d): a TELA inteira, em cache
    /// (era reconstruído por frame — 1.089 vértices + índices descartados).
    mesh_2d: Option<CrtMesh>,
    /// 128 glyphs laid out horizontally, white on transparent (2D path).
    font: Fonts,
    images: HashMap<u64, ImgTex>,
    /// The current inner-screen rect (the tube opening).
    screen: Rect,
    /// The side panel content (game path only, plan §3.2). `None` = no game
    /// loaded — the idle/root screen (§3.2 item 1's "Inserir cartucho"
    /// button) draws there instead.
    panel: Option<PanelInfo>,
    /// Elapsed time to show at the bottom of the panel; the caller updates
    /// this once a frame (`set_session_time`).
    session: Duration,
    /// The pause book's content (plan §3.2/§3.4), set once on entering pause
    /// and read every frame while `present_pause` is what's on screen.
    pause: Option<PauseNote>,
    /// A save/load-state or print slot picker (plan revision), set on
    /// opening one and read every frame while `present_modal` is on screen.
    modal: Option<ModalInfo>,
    fullscreen: bool,
    /// Clickable panel buttons drawn last frame, in output/canvas coordinates
    /// — `hit_panel_button` scans this. Repopulated by `present_frame`/
    /// `present_static` right after `draw_panel`.
    panel_buttons: Vec<(PanelButton, Rect)>,
    /// Clickable buttons on the pause book screen ("Continuar"/"Avancar
    /// quadro") drawn last frame — `hit_pause_button` scans this. The pause
    /// book replaces the whole window (no side panel drawn alongside it), so
    /// it needs its own list rather than sharing `panel_buttons`.
    pause_buttons: Vec<(PanelButton, Rect)>,
    /// Clickable buttons on the modal dialog drawn last frame —
    /// `hit_modal_button` scans this, same pattern as `pause_buttons`.
    modal_buttons: Vec<(PanelButton, Rect)>,
    /// Os botões acima seguem a curva do vidro (a tela dos memory cards).
    modal_curved: bool,
    /// The shelf's own flat side panel content (plan revision) — `None`
    /// outside the shelf (game/idle screens keep using `panel` instead).
    shelf_panel: Option<ShelfPanelInfo>,
    /// Clickable buttons on the shelf's flat panel drawn last frame —
    /// `hit_shelf_button` scans this, same pattern as `panel_buttons`.
    shelf_buttons: Vec<(ShelfButton, Rect)>,
    /// The settings screen's own flat panel content (plan revision) — `None`
    /// outside settings.
    settings_panel: Option<SettingsPanelInfo>,
    /// Clickable buttons on the settings panel drawn last frame —
    /// `hit_settings_button` scans this.
    settings_buttons: Vec<(SettingsButton, Rect)>,
    /// The audio subsystem handle, for the ambient static hiss (plan
    /// revision: "som de chiado de tv fora do ar") — the hiss engine itself
    /// lives here because `present_static` is where "TV fora do ar" happens.
    audio: AudioSubsystem,
    /// Whether the ambient hiss should play at all — the settings toggle,
    /// off by default. App-side gate; `present_static` only queues while
    /// this is set.
    static_hiss: bool,
    /// The open hiss stream, kept across frames (idle loops at 60fps);
    /// `None` until the first hissing static frame after the toggle turns
    /// on.
    hiss: Option<AudioOut>,
    /// XORSHIFT state for the hiss samples — same generator the power
    /// bursts use, so the texture of the noise matches.
    hiss_rng: u32,
    /// The idle screen's core-download prompt (plan revision): `Some(label)`
    /// draws a warning plus this button in the idle panel — the label is the
    /// app's own live status ("Baixar núcleo" / progress text). `None`
    /// restores the plain idle panel.
    idle_core_prompt: Option<String>,
    /// O modo dev (plan revision: "konami code na tela inicial do app ...
    /// habilitar botão em cima da configuração") — desligado até o app
    /// religar; ligado, o painel da tela inicial desenha um botão "Dev"
    /// logo acima do "Configurações". Session-only: nunca é persistido, o
    /// segredo não vaza para arquivo nenhum.
    dev_mode: bool,
    /// Linha de status do download do núcleo no painel da tela inicial
    /// (plan revision: "cliquei no icone verde de update do nucleo mas nao
    /// abriu nada") — o download é em segundo plano e o rótulo dele só
    /// existia na tela de setup; aqui o idle mostra "baixando… X MB",
    /// "núcleo atualizado!" ou o motivo da falha.
    core_status: Option<String>,
    /// The foley stream (app-supplied one-shots: insert/eject/power/reset,
    /// plan revision) — opened lazily on the first sound and kept alive for
    /// the process, because a stream dropped right after `queue` destroys
    /// the queued audio before the device ever plays it (the bug that made
    /// the first foley attempt silent).
    foley: Option<AudioOut>,
    /// Última vez que o foley teve som na fila (ver `reap_idle_audio`).
    foley_busy_at: Instant,
    /// A TV: `None` = ligada; ver `tvset.rs`.
    tv_power: Option<TvPower>,
    /// O que envelhece a TV: burn-in e os sons do aparelho.
    tube: Tube,
    /// O teclado na tela sobre o diálogo ou o caderno aberto.
    osk: Option<(Osk, TextField, String)>,
    /// O menu OSD de imagem aberto: o item em ajuste e o último toque.
    tv_menu: Option<(usize, Instant)>,
    /// O foco do controle e quantos quadros ele ainda vale.
    pad_focus: Option<(PadFocus, u8)>,
    /// Ajustes de imagem (neutro = quadro sem processamento).
    picture: Picture,
    composite: bool,
    /// Rascunhos do filtro de imagem, reaproveitados entre quadros.
    picture_buf: Vec<u8>,
    picture_tmp: Vec<u8>,
    /// Volume da TV, 0..=16 (o jogo multiplica a amostra por isso).
    volume: u8,
    /// Até quando o OSD de barrinhas de volume fica na tela.
    volume_osd_until: Option<Instant>,
    /// Os rects dos controles do queixo, registrados a cada frame.
    tv_power_buttons: Option<TvChinControls>,
    /// O vidro morto pronto numa textura (refeita só ao mudar o tamanho).
    dead_glass: Option<DeadGlass>,
    /// A foto do tubo no instante em que o desligar começa (a imagem que se
    /// esmaga numa linha).
    collapse_snap: Option<Tex>,
    /// O loop do leitor de CD (hesitação do core): stream dedicado com fade
    /// de entrada/saída — nunca corta o som no meio seco.
    cd_noise: Option<CdNoise>,
    /// The "CH 3" channel banner's deadline during gameplay (plan revision:
    /// "quando ligar o console, mostrar por 3 segundos e remover da tela")
    /// — `None` means not showing. The static path (`present_static`)
    /// always draws it instead: no signal, same as an old TV parked on
    /// channel 3.
    ch3_until: Option<Instant>,
    /// Where the cabinet actually drew last frame, in real window/output
    /// pixels — native for displays in the 16:10..16:9 band, else a centered
    /// 16:9 letterbox/pillarbox (plan: don't distort on an ultrawide).
    /// Every other stored rect (`screen`, `panel_buttons`, …) lives in this
    /// rect's own local space; `window_to_output` subtracts its offset
    /// before any hit-test runs.
    canvas_rect: Rect,
    /// The cabinet's own nameplate, printed into the chin by `draw_brand` on
    /// every screen (plan revision: "mostrar versao do app e do PCSX Rearmed, onde
    /// esta o nome do app na tv") — starts as just `BRAND`, but the app sets
    /// it once at startup (and again after a core swap) to also carry the
    /// app/core version, via `set_nameplate`.
    nameplate: String,
    /// Per-nameplate-line "tem update" flags (plan revision: "quando tiver
    /// update do app ou do PCSX Rearmed não mostrar mais a tela cheia e sim um
    /// icone verde no nameplate do lado de cada um") — `(app, core)`. When
    /// set, `draw_brand` prints a small green dot right after that line
    /// (line 0 = app version, line 1 = PCSX Rearmed version); the app flips them
    /// via `set_nameplate_updates` once its startup check reports something.
    nameplate_updates: (bool, bool),
    /// Os rects das setas verdes de update no nameplate (app, core) —
    /// preenchidos a cada frame do caminho estático; o idle usa para
    /// abrir os fluxos de atualização (plan revision: "ao clicar no icone
    /// verde de atualizar, atualizar").
    update_arrows: (Option<Rect>, Option<Rect>),
    /// A fila de avisos do queixo ("CARD EJETADO"...): só a frente aparece,
    /// some por tempo e dá lugar à próxima.
    osd_queue: VecDeque<OsdEntry>,
    /// O aviso residente do chin na abertura — "em qual binário eu estou?"
    /// (versão + renderer ativo) tem resposta na TV, não no log; caindo em
    /// software, o aviso degradado toma o lugar. `None` = prazo vencido.
    chin_notice: Option<ChinNotice>,
    /// O painel de desempenho do modo dev ("infos de desempenho" no menu
    /// dev): "~N FPS / CPU T / RAM M" no topo central da TV. Os números
    /// chegam por `set_perf_readout` (runner, 1×/s, leituras de sistema
    /// throttled); sem o painel ligado, nada é desenhado.
    perf_overlay: bool,
    perf_fps: u32,
    perf_cpu: Option<u32>,
    perf_ram_mb: Option<u32>,
    /// Fechar, minimizar e maximizar, onde foram desenhados no último quadro.
    window_buttons: WindowButtons,
    /// Ver [`Cabinet::set_capture_size`].
    capture_size: Option<(u32, u32)>,
    /// O ÚLTIMO campo, sempre: os campos caem na ordem de declaração, e toda
    /// [`Tex`] acima precisa do renderer vivo para se destruir.
    canvas: WindowCanvas,
}

/// Um aviso na fila do queixo, com o prazo.
struct OsdEntry {
    lines: Vec<String>,
    until: Instant,
}

/// O alvo do anel de foco do controle (ver [`Cabinet::set_pad_focus`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadFocus {
    Panel(PanelButton),
    Tv(TvControl),
    Arrow(UpdateArrow),
}

/// Quadros que o anel de foco do controle vale a cada `set_pad_focus` — a
/// tela dona renova todo quadro; menos que isto = não renovado.
const PAD_FOCUS_TTL: u8 = 3;
/// O azul claro do anel de foco.
const FOCUS: (u8, u8, u8) = (134, 176, 236);

/// A clickable spot in the side panel: the idle screen's "Inserir cartucho"
/// button, or one of the in-game console commands. `hit_panel_button` turns a
/// click into one of these; the caller (idle screen / `run_game`) decides
/// what each one does. `Hash` is for `runner`'s brief "done!" flash on
/// silent actions (screenshot, note capture, save/load) — keyed by button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelButton {
    Insert,
    Settings,
    /// The idle screen's dev-mode button (plan revision: "habilitar botão em
    /// cima da configuração") — only drawn while the app's dev mode is on,
    /// which only the Konami code on the idle screen can turn on. The dev
    /// menu itself lives app-side.
    Dev,
    /// The idle screen's "Manual do console" button — opens the console's
    /// own PDF manual on the tube; the reader itself lives app-side.
    ConsoleManual,
    /// The idle screen's "Baixar núcleo" button (plan revision: "ao iniciar
    /// o app pela primeira vez e/ou nao tiver o core na pasta, mostrar
    /// botão para baixar") — only drawn while the core is missing; the
    /// download itself lives app-side.
    CoreDownload,
    Power,
    Eject,
    Reset,
    /// Os botões de memory card do painel (plano §3): clicar abre a
    /// biblioteca de cards do slot — a troca em si só acontece desligado (a
    /// trava é do runner, igual à do ejetar).
    Cards1,
    /// O botão ANALOG da entrada 1 — o botão do DualShock: liga o modo
    /// analógico E a vibração (o LED vermelho vira verde).
    Analog1,
    /// As setas do print e da anotação fixados no painel, quando há mais de
    /// um de cada.
    PanelPhotoPrev,
    PanelPhotoNext,
    PanelTextPrev,
    PanelTextNext,
    /// Pauses and opens the notebook in one click (plan revision — replaces
    /// the old separate "Pausar" button; "Nota" moved to `PrintScreen`).
    Notebook,
    /// Grabs the current frame and opens a modal to pick which of the 15
    /// note slots to save it into, with a name (plan revision — replaces
    /// the old direct-capture "Nota" button and its slot cycler).
    PrintScreen,
    /// Opens a modal to pick which of the save-state slots to write into
    /// (plan revision — used to save straight into a pre-cycled slot).
    SaveState,
    /// Opens a modal to pick which save-state slot to load, mirroring
    /// `SaveState`.
    LoadState,
    /// One slot row inside whichever modal (`SaveState`/`LoadState`/
    /// `PrintScreen`) is open right now, or one cheat row inside the Cheats
    /// modal (plan revision — same click addresses both a pick and a
    /// toggle; which it means depends on which modal is open). `u16`, not
    /// `u8` (plan revision): a database-heavy game's Cheats list can run
    /// well past 255 rows.
    ModalSlot(u16),
    /// A tela dos memory cards: criar um vazio, usar/ejetar o escolhido,
    /// renomear, e apagar em dois passos.
    CardNew,
    CardUse,
    CardRename,
    CardDelete,
    CardDeleteConfirm,
    CardDeleteCancel,
    /// Confirm the modal's text step (naming a print).
    ModalConfirm,
    /// Back out of whichever modal is open, discarding any choice so far.
    ModalCancel,
    /// Scroll the modal's row grid up/down by one page — only drawn (and
    /// so only clickable) once the row count overflows the card.
    ModalScrollUp,
    ModalScrollDown,
    /// Drawn only on the pause book screen (not the side panel): resume play.
    PauseContinue,
    /// Pause book: step the right page (the photo album) to an earlier/
    /// later print slot.
    PauseNotePrev,
    PauseNoteNext,
    /// Pause book: open the editor for the left page's currently-shown
    /// text-note slot (plan revision — used to always append a new, blank
    /// free-text page; now edits whichever of the 15 slots is showing,
    /// pre-filled with its saved content).
    PauseWrite,
    /// Pause book, while writing: commit the draft to the notebook.
    PauseDraftSave,
    /// Pause book, while writing: discard the draft, back to the status view.
    PauseDraftCancel,
    /// Pause book: toggle whether the right page's shown print slot is
    /// protected from being overwritten by a future Printscreen capture.
    PauseNotePin,
    /// Pause book: open the editor for the shown print slot's caption
    /// (plan revision) — same text-editor UI as the text-note slots, a
    /// shorter limit and a different destination.
    PauseNoteName,
    /// Pause book: step the left page (the 15 text-note slots, plan
    /// revision) to an earlier/later one.
    PauseTextPrev,
    PauseTextNext,
    /// Pause book: toggle whether the left page's shown text-note slot is
    /// protected from a future overwrite *or delete* (plan revision).
    PauseTextPin,
    /// Pause book: clear the left page's shown text-note slot (plan
    /// revision) — dimmed/unclickable while it's pinned.
    PauseTextDelete,
}
/// O fundo sobre o qual o modal é composto (`present_modal`): a estática
/// da TV desligada (com o nível) ou o último quadro do jogo.
#[derive(Debug, Clone, Copy)]
pub enum ModalBackdrop {
    /// TV fora do ar — o nível de ruído vem do chamador (o app usa o seu
    /// `OFF_STATIC_LEVEL`).
    Static(f32),
    /// O último quadro do jogo (retido pela plataforma).
    Frame { aspect_ratio: f32 },
}

/// A clickable spot on the shelf's own flat info panel (plan revision: the
/// shelf used to draw its details column *inside* the warped screen buffer
/// alongside the grid — "o painel nao pode estar dentro da TV" — so it now
/// sits flat next to the tube, like the in-game side panel, with its own
/// tiny button set). Separate from `PanelButton`: the shelf isn't a loaded
/// game, so none of that enum's meaning applies here.
/// As seções do corpo rolável do painel da estante (plan revision: "o cima
/// e baixo no painel faça assim os botões: capa traseira, cartucho e
/// informações") — cada botão de salto leva o corpo ao primeiro bloco da
/// seção.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelSection {
    CapaTraseira,
    Cartucho,
    Informacoes,
    /// A primeira página do manual (plan revision: "mostrar primeira
    /// pagina do manual igual mostra o back cover e cartucho / ao clicar
    /// abrir nele visualização").
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShelfButton {
    /// "Jogar", logo abaixo da logo: liga o jogo escolhido.
    Play,
    Back,
    Settings,
    /// Pula o corpo do painel para uma seção (plan revision: no lugar das
    /// antigas setas "^ Cima"/"v Baixo", três botões nomeados) — desenhados
    /// só enquanto a arte/info do jogo focused transborda o painel; o índice
    /// de destino o caller calcula (ele tem o [`ShelfPanelInfo`]).
    PanelJump(PanelSection),
    /// The focused game's back cover, drawn in the panel — clicking it opens
    /// the enlarged view (plan revision: "ao clicar no back cover
    /// possibilitar mostrar em tamanho maior, com botão de fechar").
    Backcover,
    /// O cartucho desenhado na aba dele (plan revision: "colocar zoom igual
    /// ao backcover no cartucho") — mesmo comportamento: clique abre a
    /// arte ampliada, "voltar"/Back fecha.
    Cartridge,
    /// Abrir o manual em PDF do jogo (plan revision: "criar botão no painel
    /// para abrir o manual") — só desenhado quando há PDF na pasta de
    /// manuais; o leitor vive no tubo, lado estante.
    Manual,
    /// Toggle the focused game's favorite marker (plan revision: "adicionar
    /// marcador de favorito nos jogos") — drawn by `draw_shelf_panel` when
    /// `ShelfPanelInfo::favorite` is `Some`.
    ToggleFavorite,
    /// "Criar .poly": junta disco, arte, manual e infos num arquivo só.
    CreatePoly,
    /// "Atualizar" (plan revision: "adicionar opção de atualizar a estante
    /// para buscar jogos novos sem precisar abrir e fechar o app") —
    /// re-scan `roms/` and rebuild the shelf.
    Refresh,
}

/// A clickable spot on the settings screen's flat panel (plan revision: "a
/// tela de configurações não está no padrão do resto do app — faça a tv na
/// mesma proporção e coloque o painel") — the sections live in the panel,
/// like the shelf's own buttons do. `Section(i)` switches the settings list
/// shown inside the tube; `Back` leaves settings entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsButton {
    Section(usize),
    Back,
}

/// Os três botões da janela, no canto da moldura.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowButton {
    Close,
    Minimize,
    Maximize,
}

/// Qual seta de update do nameplate foi clicada (plan revision: "ao
/// clicar no icone verde de atualizar (tanto do app quanto o nucleo),
/// atualizar").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdateArrow {
    /// A seta da linha do próprio app — abre o changelog + botão atualizar.
    App,
    /// A seta da linha do PCSX Rearmed — baixa e instala o core na hora.
    Core,
}

/// The settings screen's flat panel content — one button per section plus
/// the always-present "Voltar". Drawn by `draw_settings_panel`, hit-tested
/// through `hit_settings_button`; settings.rs sets it every frame like the
/// shelf does with [`ShelfPanelInfo`].
pub struct SettingsPanelInfo {
    pub title: String,
    /// Section labels, top to bottom — `Section(i)` indexes into this.
    pub sections: Vec<String>,
    /// Which section is currently shown in the tube (button drawn lit).
    pub selected: usize,
}

/// The pause book: `captures` is the fixed slot count (plan revision, 15),
/// shared by both pages — the right page's photo album and the left page's
/// text notes (plan revision: the left page used to be a status line plus
/// an always-blank "write a new page" button over an unbounded, unreadable
/// append log; now it's a slot viewer just like the right page, since
/// "I wrote something and can't see it again" was a real complaint).
struct PauseNote {
    title: String,
    /// Total slots per page (plan revision: a fixed 1..=15 for both the
    /// photo album and the text notes) — the pagination bound both share.
    captures: usize,
    /// 0-based index of the print slot currently shown on the right page.
    page: usize,
    has_thumb: bool,
    /// Whether the shown print slot is protected from a future
    /// Printscreen overwrite (plan revision), and its caption if one was
    /// given — both empty/false for a slot nobody's touched yet.
    pinned: bool,
    slot_label: String,
    /// 0-based index of the text-note slot currently shown on the left
    /// page (plan revision) — independent of `page`, the right page's own
    /// cursor.
    text_page: usize,
    /// Whether the shown text-note slot is protected from a future
    /// overwrite *or delete* (plan revision) — same meaning `pinned` has
    /// for a print slot.
    text_pinned: bool,
    /// The shown text-note slot's saved content, or `None` for an empty
    /// one (plan revision) — this is the whole point of the left page now:
    /// showing back what was actually written there.
    text_content: Option<String>,
    /// `Some(text)` while the player is editing something (plan revision:
    /// either a text-note slot or a print's caption — `draft_heading`
    /// says which): replaces the left page's content with a live, editable
    /// draft. `draft_limit` is the max character count `text` may reach —
    /// shown as a counter alongside it.
    draft: Option<String>,
    draft_limit: usize,
    draft_heading: String,
}

/// Uma linha clicável do diálogo; `enabled: false` aparece apagada e não
/// recebe clique (carregar de um slot vazio, print fixado).
struct ModalRow {
    label: String,
    enabled: bool,
}

/// Um save do memory card na tela dos cards.
#[derive(Debug, Clone, Default)]
pub struct CardSaveRow {
    pub title: String,
    /// O código do jogo e os blocos ("SLUS-00402, blocos 1 a 3").
    pub detail: String,
    /// O ícone 16×16 em RGBA gravado no save.
    pub icon: Option<Vec<u8>>,
}

/// Um memory card da biblioteca.
#[derive(Debug, Clone, Default)]
pub struct CardEntry {
    pub name: String,
    /// `false` = o arquivo não é um card (dá para apagar, não para usar).
    pub valid: bool,
    /// Os blocos ocupados, de 1 a 15.
    pub used: Vec<u8>,
    pub saves: Vec<CardSaveRow>,
}

impl CardEntry {
    fn note(&self) -> String {
        if self.valid {
            tr!(
                format!("{} of 15 blocks", self.used.len()),
                format!("{} de 15 blocos", self.used.len())
            )
        } else {
            tr!("invalid file", "arquivo inválido").to_string()
        }
    }
}

/// A tela dos memory cards (ver [`Cabinet::set_cards`]).
#[derive(Debug, Clone, Default)]
pub struct CardsView {
    pub cards: Vec<CardEntry>,
    /// O card em destaque na lista.
    pub selected: usize,
    /// O card encaixado no console, se está na lista.
    pub seated: Option<usize>,
    /// Pedindo a confirmação de apagar o card em destaque.
    pub confirm_delete: bool,
}

/// O diálogo aberto dentro da TV: a escolha de slot (`rows`), a tela dos
/// memory cards (`cards`) ou o campo de nome (`draft`, que toma o lugar dos
/// outros dois enquanto existe).
#[derive(Default)]
struct ModalInfo {
    title: String,
    rows: Vec<ModalRow>,
    /// A primeira linha visível de uma lista maior que o cartão; mantida
    /// quando `set_modal` troca as linhas do diálogo já aberto.
    scroll: usize,
    /// A linha em destaque pelo controle (`None` até ele mexer).
    cursor: Option<usize>,
    cards: Option<CardsView>,
    draft: Option<String>,
    draft_limit: usize,
    draft_heading: String,
}

/// What to draw at the top of the side panel: the `wheel` logo if we have
/// it, else the ROM's title, plus cartridge art right below when there's a
/// local file for it (plan revision — both are optional, independent of
/// each other). `commands` is the button legend (plan §3.2, item 3), one
/// clickable row per entry, rebuilt every frame by the caller since several
/// labels are live state (e.g. a "(feito!)" flash) — see
/// `Cabinet::set_commands`. `cheats` (item 4, plan §4.4) is
/// informational-only here now — `(description, on)` pairs, only the ones
/// that are on get drawn, plain text; toggling lives in its own Cheats modal
/// (plan revision), reachable from a `commands` row like any other.
struct PanelInfo {
    has_logo: bool,
    /// Há disco no drive (gira o disco e liga o poço do leitor).
    has_cartridge: bool,
    title: String,
    /// `(kind, label, enabled)` — `enabled: false` draws the row apagada
    /// (plan revision: "mostre o botão mas mostre desativado") e o clique nela continua chegando ao caller, que
    /// decide o que fazer (o runner mostra o porquê no OSD).
    commands: Vec<(PanelButton, String, bool)>,
    /// Whether the console is on right now — dims/brightens the command
    /// buttons (Eject only clunks while powered, Reset and everything past
    /// it only act while powered), and which way the Power rocker sits. Set
    /// via `Cabinet::set_powered`; starts `false` (plan revision: picking a
    /// game only inserts the cartridge, it doesn't start it — the player
    /// presses Power themselves, same as the real console).
    powered: bool,
    /// A tampa translúcida está aberta (botão OPEN) — o disco para de
    /// girar, o vidro sai de cima e o botão de remover aparece.
    lid_open: bool,
    /// Há disco no drive (some quando removido com a tampa aberta).
    disc_in: bool,
    /// Reset's rocker is momentary (plan revision): true for a short spring
    /// window right after a click, then the caller (`runner`) lets it lapse —
    /// see `Cabinet::set_reset_pressed`. Power's rocker has no such flag; its
    /// position is just `powered` itself (a real toggle, stays where left).
    reset_pressed: bool,
    /// O nome do memory card encaixado em cada slot — impresso no painel do
    /// adesivo da porta (plan revision: "mostrar o nome dele no espacinho").
    /// `None` = slot vazio, o painel fica liso.
    card1_label: Option<String>,
    /// As entradas de controle (plan revision: "no controle 1 mostrar texto
    /// conectado, no controle 2 caso não tenha mostrar o slot"; e o drag):
    /// trocados?, segunda entrada com gamepad?, entrada sob o cursor no
    /// arrasto (highlight verde).

    /// O modo analógico da entrada 1 (o botão ANALOG do DualShock):
    /// desligado = os sticks ficam mudos para o core (e a vibração junto).
    analog1: bool,
    cheats: Vec<(String, bool)>,
    has_note_thumb: bool,
    /// O nome dado ao print no caderno; vazio, sem legenda.
    note_caption: String,
    /// A pinned text-note slot's content (plan revision — independent of
    /// the photo thumbnail above: either, both, or neither can be showing
    /// at once, "mostrar apenas uma nota e/ou uma imagem"), already
    /// snippet-length by the time it gets here (see `runner::
    /// panel_text_snippet`) — the panel itself doesn't truncate anything.
    text_note: Option<String>,
    /// Qual fixado está à mostra e quantos há, a partir de 1 — com mais de um
    /// o papel ganha as setas.
    note_thumb_pos: (usize, usize),
    text_note_pos: (usize, usize),
    /// Insert/eject progress for the panel's cartridge slot (plan revision)
    /// — `None` is the resting seated state every normal frame draws;
    /// `Some((t, ejecting))` while `runner`'s animation drives it, drawn by
    /// `draw_panel_slot`. Reset to `None` by `set_panel`.
    cartridge_motion: Option<(f32, bool)>,
    /// O encaixe do memory card (plan revision — o card desliza no slot
    /// como o cartucho do SNES): `Some((t, inserindo))` com t 0..1 — 1 =
    /// encaixado. `None` = parado no estado final.
    card_motion: Option<(f32, bool)>,
}

/// Uma barra do bloco HowLongToBeat do painel — o rótulo dim em cima
/// ("história principal") e a barra colorida com o tempo dentro, largura
/// proporcional ao duration (`frac` 0..1 contra o maior tempo do jogo; o
/// desenho impõe um mínimo visível).
#[derive(Clone)]
pub struct HltbBar {
    pub label: String,
    /// O tempo formatado ("1h 59min") — escrito dentro da barra quando
    /// cabe, logo depois dela quando não cabe.
    pub text: String,
    pub frac: f32,
    pub color: (u8, u8, u8),
}

/// O bloco HowLongToBeat da aba informações — as 4 barras de tempo (como o
/// card do site: história, + extras, completista, todos os estilos) sob um
/// cabeçalho com o ícone "H". `icon` é a textura registrada pelo caller via
/// `Cabinet::set_image`; sem ela o cabeçalho fica só com o texto.
#[derive(Clone)]
pub struct HltbBars {
    pub icon: u64,
    pub rows: Vec<HltbBar>,
}

/// A seção de nota da IGDB na aba informações — cabeçalho com a logo e o
/// valor centrado. `icon` é a textura registrada pelo caller.
#[derive(Clone)]
pub struct IgdbSection {
    pub icon: u64,
    /// A nota formatada ("68 / 100").
    pub nota: String,
}

/// What the shelf's flat side panel shows for the currently-selected game
/// (plan revision — moved out of the warped screen buffer so its text reads
/// crisp and its logo doesn't bow with the tube curvature, same as the
/// in-game panel already did). `logo_img`/`cartridge_img`/`backcover_img`
/// are texture ids the shelf already cached via `Cabinet::set_image` (its
/// own per-game local art, hashed from the ROM's sha1) — `None` falls back
/// to the title in text for the logo, and simply draws nothing for the
/// other two (plan revision: "abaixo da logo... colocar o back cover
/// tambem" — a second, independent local image under the cartridge art,
/// same `assets/<kind>/<rom>.*` convention, just its own folder,
/// `assets/backcover/`). `release` is the game's release year from the
/// No-Intro DAT, if one was loaded and had it (plan revision — replaces the
/// play count here; `info` is whatever else the DAT carried beyond the bare
/// title, plus the shelf's own file/play facts ("se o DAT tiver
/// informacoes do jogo, preencher no painel") — label/value pairs, empty
/// when the DAT has nothing extra or wasn't loaded at all.
#[derive(Clone)]
pub struct ShelfPanelInfo {
    pub title: String,
    pub logo_img: Option<u64>,
    /// O botão "Jogar" abaixo da logo (há um jogo escolhido).
    pub play: bool,
    pub cartridge_img: Option<u64>,
    pub backcover_img: Option<u64>,
    pub release: Option<String>,
    pub info: Vec<(String, String)>,
    /// A seção ativa do corpo (plan revision: "a ideia é mostrar um info
    /// de cada vez mesmo em resolução grande, mudar ao clicar") — o corpo
    /// vira abas: só os blocos da seção escolhida são desenhados, e os três
    /// botões do topo trocam a seção.
    pub section: PanelSection,
    /// How many of the scrollable blocks below the logo/title header
    /// (back cover, cartridge, release, `info`) to skip before drawing —
    /// the caller's own running counter (plan revision: "criar rolagem no
    /// painel quando necessario"), reset to 0 whenever the focused game
    /// changes. `draw_shelf_panel` clamps this itself, so an over-large
    /// value (scrolled past the end) is harmless.
    pub scroll: usize,
    /// The focused game's favorite marker (plan revision: "adicionar
    /// marcador de favorito nos jogos") — `Some(false)` draws a
    /// "Favoritar" button, `Some(true)` a "Remover favorito" one (both
    /// `ShelfButton::ToggleFavorite`), `None` no button at all (history /
    /// empty panel).
    pub favorite: Option<bool>,
    /// O botão "Criar .poly": `None` sem botão (o jogo já é um), `Some(true)`
    /// enquanto um está sendo criado (apagado).
    pub create_poly: Option<bool>,
    /// A primeira página do manual em PDF (plan revision: o corpo da aba
    /// manual a mostra como as artes, e o clique nela abre o leitor).
    /// `None` = sem manual para o jogo.
    pub manual_first_page: Option<u64>,
    /// O bloco HowLongToBeat (as 4 barras de tempo com o ícone "H") no fim
    /// da aba informações — `None` e o jogo não ganha bloco nenhum (o site
    /// não conhece o jogo; tabela embutida, nada de rede).
    pub hltb: Option<HltbBars>,
    /// A seção de nota da IGDB (logo + valor) na aba informações — `None`
    /// e o jogo não ganha seção (sem nota na IGDB para ele).
    pub igdb: Option<IgdbSection>,
    /// O botão sob o foco do controle: ganha um anel em volta.
    pub focus: Option<ShelfButton>,
}

struct SrcTexture {
    tex: Tex,
    w: u32,
    h: u32,
    format: PixelFormat,
}

/// A plain RGBA texture kept at a known size.
struct SizedTex {
    tex: Tex,
    w: u32,
    h: u32,
}

struct CrtMesh {
    verts: Vec<Vertex>,
    indices: Vec<i32>,
    /// Onde a malha foi montada: a posição conta, os vértices são absolutos.
    dst: Rect,
}

/// The chamfered ring from the window edge to the recessed screen.
struct BezelMesh {
    verts: Vec<Vertex>,
    indices: Vec<i32>,
    /// Cache key: (window w, window h, screen).
    key: (u32, u32, Rect),
}

/// Uma textura com dono. O binding do SDL com `unsafe_textures` não destrói
/// nada sozinho — só junto com o renderer —, então toda textura que o
/// gabinete recria vazava a anterior até o app fechar.
///
/// Destruir exige o renderer pai vivo. Todas as `Tex` moram no `Cabinet`
/// (ou em variáveis locais dos métodos dele), e o `canvas` é o ÚLTIMO campo
/// do `Cabinet`: os campos caem na ordem de declaração, então toda `Tex`
/// é destruída antes do renderer.
pub(super) struct Tex(std::mem::ManuallyDrop<Texture>);

impl Tex {
    pub(super) fn new(tex: Texture) -> Self {
        Self(std::mem::ManuallyDrop::new(tex))
    }
}

impl std::ops::Deref for Tex {
    type Target = Texture;
    fn deref(&self) -> &Texture {
        &self.0
    }
}

impl std::ops::DerefMut for Tex {
    fn deref_mut(&mut self) -> &mut Texture {
        &mut self.0
    }
}

impl Drop for Tex {
    fn drop(&mut self) {
        // SAFETY: a textura não é usada depois daqui (é tirada do
        // ManuallyDrop uma vez só), e o renderer pai está vivo — ver o
        // comentário do tipo sobre a ordem dos campos do `Cabinet`.
        unsafe { std::mem::ManuallyDrop::take(&mut self.0).destroy() };
    }
}

struct ImgTex {
    tex: Tex,
    w: u32,
    h: u32,
    /// A caixa do conteúdo opaco dentro da textura, em texels — sem as
    /// margens transparentes da arte (`content_bbox`).
    content: (u32, u32, u32, u32),
    /// A arte tem transparência de verdade (algum pixel com alpha abaixo de
    /// 250 — render 3D em ângulo, fundo vazado). Carregada NA textura, não
    /// num registro paralelo: a textura sobrevive entre visitas à estante,
    /// e a flag tem que sobreviver junto.
    vazado: bool,
    /// As reduções pela metade (½, ¼, ⅛...): desenhar uma arte grande em
    /// poucos pixels com filtro linear só mistura 2×2 texels e serrilha.
    /// Cada nível é a média 2×2 do anterior, e o desenho usa o nível mais
    /// perto do tamanho na tela.
    mips: Vec<(Tex, u32, u32)>,
}

impl ImgTex {
    /// A textura para desenhar `src_w`×`src_h` texels (da original) em
    /// `dst_w`×`dst_h` pixels: a menor redução que ainda não fica menor que
    /// o destino. Devolve a textura e a escala do nível (1, ½, ¼...).
    fn level(&self, src_w: f32, src_h: f32, dst_w: f32, dst_h: f32) -> (&Texture, f32) {
        let ratio = (src_w / dst_w.max(1.0)).min(src_h / dst_h.max(1.0));
        let mut pick: (&Texture, f32) = (&self.tex, 1.0);
        for (tex, w, _) in &self.mips {
            let k = *w as f32 / self.w as f32;
            if ratio * k >= 1.0 {
                pick = (tex, k);
            } else {
                break;
            }
        }
        pick
    }

    /// `canvas.copy` pelo nível certo de redução. `src` em texels da
    /// original (`None` = a imagem inteira).
    fn copy_to(&self, canvas: &mut WindowCanvas, src: Option<Rect>, dst: Rect) {
        let src = src.unwrap_or_else(|| Rect::new(0, 0, self.w, self.h));
        let dpi = canvas.scale().0.max(1.0);
        let (tex, k) = self.level(
            src.width() as f32,
            src.height() as f32,
            dst.width() as f32 * dpi,
            dst.height() as f32 * dpi,
        );
        let s = sdl3::render::FRect::new(
            src.x() as f32 * k,
            src.y() as f32 * k,
            src.width() as f32 * k,
            src.height() as f32 * k,
        );
        let _ = canvas.copy(tex, s, sdl3::render::FRect::from(dst));
    }

    /// Como [`ImgTex::copy_to`] da imagem inteira, com opacidade 0..1.
    fn copy_faded(&self, canvas: &mut WindowCanvas, dst: Rect, alpha: f32) {
        if alpha >= 1.0 {
            return self.copy_to(canvas, None, dst);
        }
        let c = FColor::RGBA(1.0, 1.0, 1.0, alpha.max(0.0));
        self.copy_tinted(canvas, (0, 0, self.w, self.h), dst, c);
    }

    /// O pedaço `src` da imagem (em texels) multiplicado por uma cor.
    fn copy_tinted(
        &self,
        canvas: &mut WindowCanvas,
        src: (u32, u32, u32, u32),
        dst: Rect,
        color: FColor,
    ) {
        let dpi = canvas.scale().0.max(1.0);
        let (tex, _) = self.level(
            src.2 as f32,
            src.3 as f32,
            dst.width() as f32 * dpi,
            dst.height() as f32 * dpi,
        );
        let (x0, y0) = (dst.x() as f32, dst.y() as f32);
        let (x1, y1) = (dst.right() as f32, dst.bottom() as f32);
        let (u0, v0) = (src.0 as f32 / self.w as f32, src.1 as f32 / self.h as f32);
        let (u1, v1) = (
            (src.0 + src.2) as f32 / self.w as f32,
            (src.1 + src.3) as f32 / self.h as f32,
        );
        let v = |x: f32, y: f32, u: f32, v: f32| Vertex {
            position: sdl3::render::FPoint::new(x, y),
            color,
            tex_coord: sdl3::render::FPoint::new(u, v),
        };
        let quad = [
            v(x0, y0, u0, v0),
            v(x1, y0, u1, v0),
            v(x1, y1, u1, v1),
            v(x0, y1, u0, v1),
        ];
        let _ = canvas.render_geometry(&quad, Some(tex), &[0, 1, 2, 0, 2, 3][..]);
    }

    /// Como [`ImgTex::copy_to`], girado `angle` graus em volta do centro.
    fn copy_ex_to(
        &self,
        canvas: &mut WindowCanvas,
        src: Rect,
        dst: sdl3::render::FRect,
        angle: f64,
    ) {
        let dpi = canvas.scale().0.max(1.0);
        let (tex, k) = self.level(
            src.width() as f32,
            src.height() as f32,
            dst.w * dpi,
            dst.h * dpi,
        );
        let s = sdl3::render::FRect::new(
            src.x() as f32 * k,
            src.y() as f32 * k,
            src.width() as f32 * k,
            src.height() as f32 * k,
        );
        let _ = canvas.copy_ex(tex, s, dst, angle, None, false, false);
    }
}

/// Quantos pixels da tela por ponto da janela: 2 numa tela Retina (com a
/// janela em alta densidade), 1 nas outras.
fn pixel_scale(canvas: &WindowCanvas) -> f32 {
    let (ww, _) = canvas.window().size();
    let (pw, _) = canvas.output_size().unwrap_or((ww, 0));
    (pw as f32 / ww.max(1) as f32).max(1.0)
}

/// O tamanho do canvas em coordenadas lógicas (pontos da janela): o que o
/// layout do cabinet usa, seja qual for a densidade da tela.
fn logical_output(canvas: &WindowCanvas) -> Option<(u32, u32)> {
    let (pw, ph) = canvas.output_size().ok()?;
    let k = pixel_scale(canvas);
    Some((
        (pw as f32 / k).round() as u32,
        (ph as f32 / k).round() as u32,
    ))
}

/// As reduções pela metade de `base` (ver [`ImgTex::mips`]), feitas na
/// GPU: cada nível é o anterior copiado com filtro linear para metade do
/// tamanho, o que dá exatamente a média de 2×2 texels.
fn build_mips(canvas: &mut WindowCanvas, base: &mut Tex, w: u32, h: u32) -> Vec<(Tex, u32, u32)> {
    let mut out: Vec<(Tex, u32, u32)> = Vec::new();
    let (mut cw, mut ch) = (w, h);
    // a cópia sem mistura: os texels semitransparentes passam como estão
    base.set_blend_mode(BlendMode::None);
    while cw.max(ch) > 96 && cw >= 2 && ch >= 2 {
        let (nw, nh) = (cw / 2, ch / 2);
        let Ok(mut target) = canvas
            .create_texture_target(SdlFormat::RGBA32, nw, nh)
            .map(Tex::new)
        else {
            break;
        };
        target.set_scale_mode(SdlScaleMode::Linear);
        let prev: &mut Tex = match out.last_mut() {
            Some((t, _, _)) => t,
            None => &mut *base,
        };
        prev.set_blend_mode(BlendMode::None);
        let prev: &Tex = prev;
        let ok = canvas
            .with_texture_canvas(&mut target, |c| {
                c.set_draw_color(Color::RGBA(0, 0, 0, 0));
                c.clear();
                let _ = c.copy(prev, None, None);
            })
            .is_ok();
        if !ok {
            break;
        }
        if let Some((t, _, _)) = out.last_mut() {
            t.set_blend_mode(BlendMode::Blend);
        }
        target.set_blend_mode(BlendMode::Blend);
        out.push((target, nw, nh));
        (cw, ch) = (nw, nh);
    }
    base.set_blend_mode(BlendMode::Blend);
    out
}

impl Cabinet {
    pub(crate) fn new(
        video: &VideoSubsystem,
        audio: &AudioSubsystem,
        title: &str,
        width: u32,
        height: u32,
        fullscreen: bool,
    ) -> Result<Self, PlatformError> {
        // Fullscreen from birth, when requested (plan revision: "tem como
        // fazer abrir direto na forma correta?") — e nascendo **oculta**: o
        // macOS ainda mostrava um frame do tamanho bruto 1280×800 antes de
        // aplicar o fullscreen (com a transição nativa de zoom por cima), o
        // que lia como "abre de um tamanho e dá uma aumentada". Oculta +
        // fullscreen desde a criação, a janela só aparece quando já está no
        // formato final.
        let mut builder = video.window(title, width, height);
        builder.position_centered().resizable().high_pixel_density();
        if fullscreen {
            builder.fullscreen().hidden();
        }
        let window = builder
            .build()
            .map_err(|e| PlatformError::Sdl(e.to_string()))?;
        let mut canvas = window.into_canvas();
        log::info!(
            "video: {} | renderer: {}",
            video.current_video_driver(),
            canvas.renderer_name
        );
        // Software é o último nome da lista do hint — chegar aqui significa
        // que NENHUM driver de hardware subiu. O gabinete (warp em malha +
        // véus de alpha por frame) em CPU satura um núcleo e compete com o
        // core do emulador: loga WARN e arma o aviso no chin.
        let sw_notice = canvas.renderer_name.eq_ignore_ascii_case("software");
        if sw_notice {
            log::warn!(
                "renderer software — sem aceleração de GPU, desempenho reduzido \
                 (o ambiente pode forçar um driver via SDL_RENDER_DRIVER)"
            );
        }
        canvas.set_blend_mode(BlendMode::Blend);
        canvas.set_draw_color(Color::RGB(RECESS.0, RECESS.1, RECESS.2));
        canvas.clear();
        canvas.present();
        if fullscreen {
            // Já preparada (fullscreen aplicado, primeiro frame pronto),
            // aparece sem tamanho intermediário.
            canvas.window_mut().show();
        }

        let font = Fonts::new(build_font_atlas(&mut canvas)?);
        // Alta densidade: numa tela Retina o canvas tem o dobro de pixels da
        // janela, e o gabinete desenha em escala 2 sobre coordenadas
        // lógicas (ver `out_size_or`) — texto e formas saem na resolução da
        // tela, não ampliados.
        let (w, h) = logical_output(&canvas).unwrap_or((width, height));
        let k = pixel_scale(&canvas);
        let _ = canvas.set_scale(k, k);
        let canvas_rect = cabinet_canvas_rect(w, h);
        Ok(Self {
            src: None,
            mesh: None,
            bezel: None,
            screen_tex: None,
            noise_tex: None,
            noise: Vec::new(),
            noise_stamp: None,
            spin: 0.0,
            spin_speed: 0.0,
            spin_last: None,
            mesh_2d: None,
            font,
            images: HashMap::new(),
            screen: screen_area(canvas_rect.width(), canvas_rect.height()),
            panel: None,
            session: Duration::ZERO,
            pause: None,
            modal: None,
            fullscreen,
            panel_buttons: Vec::new(),
            pause_buttons: Vec::new(),
            modal_buttons: Vec::new(),
            modal_curved: false,
            shelf_panel: None,
            shelf_buttons: Vec::new(),
            settings_panel: None,
            settings_buttons: Vec::new(),
            audio: audio.clone(),
            idle_core_prompt: None,
            dev_mode: false,
            core_status: None,
            static_hiss: false,
            hiss: None,
            foley_busy_at: Instant::now(),
            tv_power: None,
            tube: Tube::new(),
            osk: None,
            tv_menu: None,
            pad_focus: None,
            picture: Picture::default(),
            composite: false,
            picture_buf: Vec::new(),
            picture_tmp: Vec::new(),
            volume: 16,
            volume_osd_until: None,
            tv_power_buttons: None,
            dead_glass: None,
            collapse_snap: None,
            hiss_rng: 0x2545_f491,
            foley: None,
            cd_noise: None,
            ch3_until: None,
            canvas_rect,
            nameplate: BRAND.to_string(),
            nameplate_updates: (false, false),
            update_arrows: (None, None),
            osd_queue: VecDeque::new(),
            // Só o aviso de renderer por software (degradado) aparece na
            // abertura; a versão e o nome do renderer saíram do queixo.
            chin_notice: sw_notice.then(sw_boot_notice),
            perf_overlay: std::env::var_os("POLYSTNX_PERF").is_some(),
            perf_fps: 0,
            perf_cpu: None,
            perf_ram_mb: None,
            window_buttons: WindowButtons::none(),
            capture_size: None,
            canvas,
        })
    }
}

/// A 2D drawing surface, screen-local coordinates (0,0 = top-left of the tube
/// opening). Handed to the `frame_2d` / `capture_2d` closure.
pub struct Screen<'a> {
    canvas: &'a mut WindowCanvas,
    font: &'a mut Fonts,
    images: &'a HashMap<u64, ImgTex>,
    w: u32,
    h: u32,
}

impl Screen<'_> {
    /// Size of the drawing surface.
    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub fn fill(&mut self, x: i32, y: i32, w: u32, h: u32, c: (u8, u8, u8, u8)) {
        self.canvas.set_draw_color(Color::RGBA(c.0, c.1, c.2, c.3));
        let _ = self.canvas.fill_rect(Rect::new(x, y, w, h));
    }

    /// A small filled five-point star centred on (cx, cy) — the favorite
    /// marker (plan revision: "o icone de favorito coloca uma estrela
    /// vermelha"). The font atlas has no star glyph, so it's a polygon: ten
    /// points alternating outer/inner radius, filled as a fan.
    pub fn star(&mut self, cx: i32, cy: i32, r: u32, c: (u8, u8, u8)) {
        let (cxf, cyf, rf) = (cx as f32, cy as f32, r as f32);
        let point = |k: usize| {
            let radius = if k.is_multiple_of(2) { rf } else { rf * 0.45 };
            let angle = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
            sdl3::render::FPoint::new(cxf + radius * angle.cos(), cyf + radius * angle.sin())
        };
        let vtx = |p: sdl3::render::FPoint| Vertex {
            position: p,
            color: FColor::RGBA(
                c.0 as f32 / 255.0,
                c.1 as f32 / 255.0,
                c.2 as f32 / 255.0,
                1.0,
            ),
            tex_coord: sdl3::render::FPoint::new(0.0, 0.0),
        };
        let mut verts = vec![vtx(sdl3::render::FPoint::new(cxf, cyf))];
        for k in 0..10 {
            verts.push(vtx(point(k)));
        }
        let mut indices = Vec::with_capacity(30);
        for k in 1..=10 {
            indices.extend_from_slice(&[0, k, k % 10 + 1]);
        }
        let _ = self
            .canvas
            .render_geometry(&verts, None::<&Texture>, &indices[..]);
    }

    /// Uma elipse cheia centrada em (cx, cy) — os botões redondos do
    /// controle desenhado na tela de controles.
    pub fn ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: (u8, u8, u8, u8)) {
        const SEG: usize = 40;
        let color = FColor::RGBA(
            c.0 as f32 / 255.0,
            c.1 as f32 / 255.0,
            c.2 as f32 / 255.0,
            c.3 as f32 / 255.0,
        );
        let vtx = |x: f32, y: f32| Vertex {
            position: sdl3::render::FPoint::new(x, y),
            color,
            tex_coord: sdl3::render::FPoint::new(0.0, 0.0),
        };
        let mut verts = Vec::with_capacity(SEG + 1);
        verts.push(vtx(cx, cy));
        for k in 0..SEG {
            let t = k as f32 / SEG as f32 * std::f32::consts::TAU;
            verts.push(vtx(cx + rx * t.cos(), cy + ry * t.sin()));
        }
        let mut indices = Vec::with_capacity(SEG * 3);
        for k in 1..=SEG as i32 {
            indices.extend_from_slice(&[0, k, k % SEG as i32 + 1]);
        }
        let _ = self
            .canvas
            .render_geometry(&verts, None::<&Texture>, &indices[..]);
    }

    /// Um quadrilátero cheio, de cantos livres (sentido horário) — a
    /// etiqueta de papel torta do cartucho genérico.
    pub fn quad(&mut self, pts: [(f32, f32); 4], c: (u8, u8, u8, u8)) {
        let color = FColor::RGBA(
            c.0 as f32 / 255.0,
            c.1 as f32 / 255.0,
            c.2 as f32 / 255.0,
            c.3 as f32 / 255.0,
        );
        let verts = pts.map(|(x, y)| Vertex {
            position: sdl3::render::FPoint::new(x, y),
            color,
            tex_coord: sdl3::render::FPoint::new(0.0, 0.0),
        });
        let _ = self
            .canvas
            .render_geometry(&verts, None::<&Texture>, &[0, 1, 2, 0, 2, 3][..]);
    }

    /// `s` escrito à mão: a linha corre inclinada `slope` (px por px) a
    /// partir de `(x, y)`, e cada letra ganha um tremido próprio — sobe ou
    /// desce um pouco, gira alguns graus, encolhe ou cresce um tico, sai
    /// com mais ou menos tinta. O sorteio vem de `seed`, então o mesmo
    /// texto sai sempre com a mesma letra. Devolve o avanço em x.
    pub fn text_hand(
        &mut self,
        (x, y): (f32, f32),
        slope: f32,
        size: f32,
        c: (u8, u8, u8),
        s: &str,
        seed: u32,
    ) -> f32 {
        let mut r = seed.wrapping_mul(2_654_435_761) | 1;
        let mut rnd = move || {
            r ^= r << 13;
            r ^= r >> 17;
            r ^= r << 5;
            (r >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
        };
        let k = size / GLYPH_H as f32;
        let adv = GLYPH_W as f32 * k * 0.92;
        // Uma onda lenta na linha, de quem escreve sem régua.
        let (wave_f, wave_p) = (0.6 + 0.3 * rnd(), rnd() * 3.0);
        let angle = slope.atan().to_degrees() as f64;
        let mut pen = 0.0f32;
        for (i, ch) in s.chars().enumerate() {
            let jit = (rnd(), rnd(), rnd(), rnd());
            if ch != ' ' {
                let idx = glyph_index(ch);
                let g = 1.0 + 0.08 * jit.0;
                let (gw, gh) = (GLYPH_W as f32 * k * g, GLYPH_H as f32 * k * g);
                let lift = (i as f32 * wave_f + wave_p).sin() * size * 0.05 + jit.1 * size * 0.04;
                let ink = 0.8 + 0.2 * jit.3;
                self.font.set_color_mod(
                    (c.0 as f32 * ink) as u8,
                    (c.1 as f32 * ink) as u8,
                    (c.2 as f32 * ink) as u8,
                );
                let src = Rect::new(idx as i32 * GLYPH_W as i32, 0, GLYPH_W, GLYPH_H);
                let dst =
                    sdl3::render::FRect::new(x + pen, y + pen * slope + lift + (size - gh), gw, gh);
                // Duas passadas meio pixel ao lado: o traço da caneta, mais
                // grosso que o da fonte.
                for nudge in [0.0, size * 0.035] {
                    let mut at = dst;
                    at.x += nudge;
                    let _ = self.canvas.copy_ex(
                        self.font,
                        src,
                        at,
                        angle + jit.2 as f64 * 6.0,
                        None,
                        false,
                        false,
                    );
                }
            }
            pen += adv * (1.0 + 0.06 * jit.0);
        }
        pen
    }

    pub fn outline(&mut self, x: i32, y: i32, w: u32, h: u32, thick: u32, c: (u8, u8, u8, u8)) {
        let t = thick as i32;
        self.fill(x, y, w, thick, c);
        self.fill(x, y + h as i32 - t, w, thick, c);
        self.fill(x, y, thick, h, c);
        self.fill(x + w as i32 - t, y, thick, h, c);
    }

    /// Texto Inter com o topo da linha em `top` (`line-height: normal`).
    pub fn ui(&mut self, x: f32, top: f32, st: ui_font::Ui, s: &str) -> f32 {
        self.font.text(self.canvas, x, top, st, s)
    }

    /// Texto Inter centrado na vertical em `mid`.
    pub fn ui_mid(&mut self, x: f32, mid: f32, st: ui_font::Ui, s: &str) -> f32 {
        self.font.text_mid(self.canvas, x, mid, st, s)
    }

    /// Texto Inter com a linha de base em `baseline` (o `y` de um `<text>`
    /// de SVG).
    pub fn ui_baseline(&mut self, x: f32, baseline: f32, st: ui_font::Ui, s: &str) -> f32 {
        self.font.draw_baseline(self.canvas, x, baseline, st, s)
    }

    /// Uma linha de pixel `py` de `l` a `r`, com as pontas anti-serrilhadas
    /// — para formas que o desenho monta linha a linha.
    pub fn hspan(&mut self, py: i32, l: f32, r: f32, c: (u8, u8, u8, u8)) {
        ui_shapes::row(self.canvas, py, l, r, c, 1.0);
    }

    /// Traço com pontas redondas (poli-linhas), espessura `w`.
    pub fn stroke(&mut self, lines: &[Vec<(f32, f32)>], w: f32, c: (u8, u8, u8)) {
        ui_shapes::stroke(self.canvas, lines, w, c);
    }

    /// Texto Inter centrado no retângulo.
    pub fn ui_in(&mut self, r: (i32, i32, u32, u32), st: ui_font::Ui, s: &str) -> f32 {
        self.font
            .text_in(self.canvas, Rect::new(r.0, r.1, r.2, r.3), st, s)
    }

    /// Texto Inter alinhado à direita em `right`, centrado em `mid`.
    pub fn ui_right(&mut self, right: f32, mid: f32, st: ui_font::Ui, s: &str) -> f32 {
        self.font.text_right(self.canvas, right, mid, st, s)
    }

    /// Texto Inter quebrado em `max_w`; devolve o y abaixo da última linha.
    pub fn ui_wrapped(
        &mut self,
        x: f32,
        top: f32,
        max_w: f32,
        line_h: f32,
        st: ui_font::Ui,
        s: &str,
    ) -> f32 {
        self.font.wrapped(self.canvas, x, top, max_w, line_h, st, s)
    }

    /// Retângulo de cantos arredondados (anti-serrilhado por linha).
    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: (u8, u8, u8, u8)) {
        ui_shapes::round_rect(self.canvas, x, y, w, h, r, c);
    }

    /// Círculo cheio.
    pub fn disc(&mut self, cx: f32, cy: f32, r: f32, c: (u8, u8, u8, u8)) {
        ui_shapes::round_rect(self.canvas, cx - r, cy - r, r * 2.0, r * 2.0, r, c);
    }

    /// Faixa com degradê vertical de `top` a `bottom`.
    pub fn vgradient(
        &mut self,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
        top: (u8, u8, u8),
        bottom: (u8, u8, u8),
    ) {
        ui_shapes::vgradient(self.canvas, x, y, w, h, top, bottom);
    }

    /// Draw `s` at `(x, y)`, `scale`x the glyph cell. Returns the advance width.
    pub fn text(&mut self, x: i32, y: i32, scale: u32, c: (u8, u8, u8), s: &str) -> i32 {
        self.font.set_color_mod(c.0, c.1, c.2);
        let cell = (GLYPH_W * scale) as i32;
        let mut pen = x;
        for ch in s.chars() {
            let idx = glyph_index(ch);
            if ch != ' ' {
                let src = Rect::new(idx as i32 * GLYPH_W as i32, 0, GLYPH_W, GLYPH_H);
                let dst = Rect::new(pen, y, GLYPH_W * scale, GLYPH_H * scale);
                let _ = self.canvas.copy(self.font, src, dst);
            }
            pen += cell;
        }
        pen - x
    }

    /// Word-wrap `s` into `max_w`, returning the y past the last line.
    pub fn text_wrapped(
        &mut self,
        x: i32,
        y: i32,
        max_w: u32,
        scale: u32,
        c: (u8, u8, u8),
        s: &str,
    ) -> i32 {
        let cols = (max_w / (GLYPH_W * scale)).max(1) as usize;
        let row = (GLYPH_H * scale) as i32;
        let mut line = String::new();
        let mut line_len = 0usize;
        let mut cy = y;
        for word in s.split_whitespace() {
            let word_len = word.chars().count();
            if !line.is_empty() && line_len + 1 + word_len > cols {
                self.text(x, cy, scale, c, &line);
                cy += row + 2;
                line.clear();
                line_len = 0;
            }
            if !line.is_empty() {
                line.push(' ');
                line_len += 1;
            }
            line.push_str(word);
            line_len += word_len;
            // `.chars()` (not `split_at`, byte-indexed): a wrap point that
            // fell mid-character would panic on any accented/multi-byte word.
            while line_len > cols {
                let head: String = line.chars().take(cols).collect();
                let tail: String = line.chars().skip(cols).collect();
                self.text(x, cy, scale, c, &head);
                cy += row + 2;
                line = tail;
                line_len = line.chars().count();
            }
        }
        if !line.is_empty() {
            self.text(x, cy, scale, c, &line);
            cy += row + 2;
        }
        cy
    }

    /// Height [`Screen::text_wrapped`] would take for `s`, without drawing.
    pub fn wrapped_height(&self, max_w: u32, scale: u32, s: &str) -> i32 {
        wrapped_height(max_w, scale, s)
    }

    /// Clip drawing to `rect`; `None` clears the clip.
    pub fn clip(&mut self, rect: Option<(i32, i32, u32, u32)>) {
        self.canvas.set_clip_rect(match rect {
            Some((x, y, w, h)) => ClippingRect::Some(Rect::new(x, y, w, h)),
            None => ClippingRect::None,
        });
    }

    pub fn has_image(&self, id: u64) -> bool {
        self.images.contains_key(&id)
    }

    /// A imagem `id` tem transparência de verdade (fundo vazado) — o gêmeo
    /// do [`Cabinet::image_vazado`] para o desenho da estante.
    pub fn image_vazado(&self, id: u64) -> bool {
        self.images.get(&id).is_some_and(|img| img.vazado)
    }

    /// Draw image `id` letterboxed inside the box, centered. No-op if unknown.
    pub fn image_fit(&mut self, id: u64, x: i32, y: i32, bw: u32, bh: u32) {
        let Some(img) = self.images.get(&id) else {
            return;
        };
        let (iw, ih) = (img.w as f32, img.h as f32);
        let scale = (bw as f32 / iw).min(bh as f32 / ih);
        let dw = (iw * scale).round() as i32;
        let dh = (ih * scale).round() as i32;
        let dx = x + (bw as i32 - dw) / 2;
        let dy = y + (bh as i32 - dh) / 2;
        img.copy_to(
            self.canvas,
            None,
            Rect::new(dx, dy, dw.max(1) as u32, dh.max(1) as u32),
        );
    }

    /// A arte preenchendo 100% do rect (`object-fit: cover`): escala pelo
    /// maior fator e recorta o excesso, centrado na horizontal e com a
    /// base no fundo do rect — a capa da estante sempre cheia no tile.
    pub fn image_fill(&mut self, id: u64, x: i32, y: i32, bw: u32, bh: u32) {
        let Some(img) = self.images.get(&id) else {
            return;
        };
        let (iw, ih) = (img.w as f32, img.h as f32);
        let scale = (bw as f32 / iw).max(bh as f32 / ih);
        let dw = (iw * scale).round() as i32;
        let dh = (ih * scale).round() as i32;
        let dx = x + ((bw as i32 - dw) / 2);
        let dy = y + (bh as i32 - dh); // base ancorada no fundo
        self.canvas.set_clip_rect(Some(Rect::new(x, y, bw, bh)));
        img.copy_to(
            self.canvas,
            None,
            Rect::new(dx, dy, dw.max(1) as u32, dh.max(1) as u32),
        );
        self.canvas.set_clip_rect(None);
    }

    /// A página do leitor em MODO ZOOM: a página cabe na LARGURA do rect
    /// (muito maior que o fit da área) e rola na VERTICAL com `pan`
    /// (0.0 = topo, 1.0 = fim) — leitura de revista de verdade, roda da
    /// roda do mouse para cima e para baixo.
    pub fn image_scroll_v(&mut self, id: u64, rect: (i32, i32, u32, u32), pan: f32) {
        let Some(img) = self.images.get(&id) else {
            return;
        };
        let (rw, rh) = (rect.2 as f32, rect.3 as f32);
        let aspect = img.w as f32 / img.h.max(1) as f32;
        let dw = rw;
        let dh = rw / aspect.max(0.0001);
        let max_off = (dh - rh).max(0.0);
        let dx = rect.0 as f32;
        let dy = rect.1 as f32 - max_off * pan.clamp(0.0, 1.0);
        self.canvas
            .set_clip_rect(Some(Rect::new(rect.0, rect.1, rect.2, rect.3)));
        img.copy_to(
            self.canvas,
            None,
            Rect::new(
                dx.round() as i32,
                dy.round() as i32,
                dw.max(1.0) as u32,
                dh.max(1.0) as u32,
            ),
        );
        self.canvas.set_clip_rect(None);
    }

    /// O tamanho do conteúdo da imagem `id` (sem as margens transparentes
    /// da arte vazada) — a estante calcula o retângulo da capa antes de
    /// desenhá-la, para o halo de seleção abraçar a capa.
    pub fn image_content_size(&self, id: u64) -> Option<(u32, u32)> {
        self.images
            .get(&id)
            .map(|i| (i.content.2.max(1), i.content.3.max(1)))
    }

    /// Como [`Screen::image_fit_bottom`], mas recortando as margens
    /// transparentes da arte (o `content` da textura): a caixa 3D vazada
    /// ocupa a mesma altura que uma capa chapada, em vez de encolher pelo
    /// canvas vazio em volta. Devolve o retângulo efetivamente desenhado
    /// (`None` se a imagem não existe) — a estante veste a capa por ele.
    pub fn image_fit_content_bottom(
        &mut self,
        id: u64,
        x: i32,
        y: i32,
        bw: u32,
        bh: u32,
    ) -> Option<Rect> {
        let img = self.images.get(&id)?;
        let (cx, cy, cw, ch) = img.content;
        let (iw, ih) = (cw.max(1) as f32, ch.max(1) as f32);
        let scale = (bw as f32 / iw).min(bh as f32 / ih);
        let dw = ((iw * scale).round() as i32).max(1);
        let dh = ((ih * scale).round() as i32).max(1);
        let dst = Rect::new(
            x + (bw as i32 - dw) / 2,
            y + bh as i32 - dh,
            dw as u32,
            dh as u32,
        );
        let src = Rect::new(cx as i32, cy as i32, cw.max(1), ch.max(1));
        img.copy_to(self.canvas, Some(src), dst);
        Some(dst)
    }

    /// Como [`Screen::image_fit`], com a arte ancorada na BASE do rect —
    /// para capa vazada (render 3D em ângulo, fundo transparente): a caixa
    /// pousa com a base na prateleira em vez de flutuar centrada.
    pub fn image_fit_bottom(&mut self, id: u64, x: i32, y: i32, bw: u32, bh: u32) {
        let Some(img) = self.images.get(&id) else {
            return;
        };
        let (iw, ih) = (img.w as f32, img.h as f32);
        let scale = (bw as f32 / iw).min(bh as f32 / ih);
        let dw = (iw * scale).round() as i32;
        let dh = (ih * scale).round() as i32;
        let dx = x + (bw as i32 - dw) / 2;
        let dy = y + bh as i32 - dh;
        img.copy_to(
            self.canvas,
            None,
            Rect::new(dx, dy, dw.max(1) as u32, dh.max(1) as u32),
        );
    }
}

impl Cabinet {
    /// As linhas do queixo neste quadro: o aviso da frente da fila (os
    /// vencidos saem) ou, sem nenhum, o da abertura degradada enquanto vive.
    fn chin_lines(&mut self) -> Vec<(String, (u8, u8, u8))> {
        let now = Instant::now();
        while self.osd_queue.front().is_some_and(|e| e.until <= now) {
            self.osd_queue.pop_front();
        }
        if let Some(e) = self.osd_queue.front() {
            let color = |i: usize| if i == 0 { OSD_GREEN } else { LIGHT_GREY_ROW };
            return e
                .lines
                .iter()
                .enumerate()
                .map(|(i, l)| (l.clone(), color(i)))
                .collect();
        }
        match &self.chin_notice {
            Some(n) if now < n.until => n.lines.clone(),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fit_aspect_in, screen_area, sw_notice_rows, tube_area, wrapped_height, GLYPH_H, OSD_GREEN,
    };
    use sdl3::rect::Rect;

    #[test]
    fn sw_notice_rows_pin_the_degraded_contract() {
        let rows = sw_notice_rows();
        // Título no âmbar de aviso (jamais o verde do OSD — degradado não é
        // "tudo certo"), consequência no cinza claro do chin.
        assert_eq!(rows[0].0, "SEM ACELERAÇÃO DE GPU");
        assert_ne!(rows[0].1, OSD_GREEN);
        assert_eq!(rows[1], ("DESEMPENHO REDUZIDO", (235, 235, 225)));
    }

    #[test]
    fn perf_line_omits_unavailable_segments_and_stays_ascii() {
        use super::perf_line;
        assert_eq!(
            perf_line(34, Some(52), Some(84)),
            "34 FPS  CPU 52C  RAM 84 MB"
        );
        // Sem sysfs/proc (macOS, permissão negada): só o fps — sem placeholders.
        assert_eq!(perf_line(60, None, None), "60 FPS");
        assert_eq!(perf_line(60, Some(61), None), "60 FPS  CPU 61C");
    }

    #[test]
    fn content_bbox_finds_the_opaque_region() {
        // 4x3 image: only the middle row's middle two pixels are opaque.
        let mut rgba = vec![0u8; 4 * 3 * 4];
        for (x, y) in [(1usize, 1usize), (2, 1)] {
            rgba[(y * 4 + x) * 4 + 3] = 255;
        }
        assert_eq!(super::content_bbox(4, 3, &rgba), (1, 1, 2, 1));
        // A fully opaque image gets the full canvas; a fully transparent
        // one falls back to it too (no empty box to fit).
        let solid = vec![255u8; 2 * 2 * 4];
        assert_eq!(super::content_bbox(2, 2, &solid), (0, 0, 2, 2));
        assert_eq!(super::content_bbox(2, 2, &[0u8; 2 * 2 * 4]), (0, 0, 2, 2));
    }

    #[test]
    fn screen_area_insets_with_a_wider_chin() {
        let s = screen_area(1000, 1000);
        assert_eq!((s.x(), s.y()), (12, 50));
        assert_eq!((s.width(), s.height()), (976, 865));
        // Never collapses to nothing on a tiny window.
        assert!(screen_area(4, 4).width() >= 16);
    }

    #[test]
    fn the_glass_takes_almost_the_whole_tv() {
        // 1280×800 com painel de 360 e 1920×1080 com painel de 500.
        let s = tube_area(920, 800);
        assert_eq!((s.x(), s.width()), (11, 898));
        assert!((56..=60).contains(&s.y()) && (670..=676).contains(&s.height()));
        let s = tube_area(1420, 1080);
        assert!((1240..=1250).contains(&s.width()) && (930..=938).contains(&s.height()));
        assert!((52..=56).contains(&s.y()));
        // Sempre 4:3 e sempre dentro da janela.
        for (w, h) in [(920, 720), (700, 900), (320, 200), (2000, 700)] {
            let s = tube_area(w, h);
            assert!(s.left() >= 0 && s.right() <= w as i32 && s.bottom() <= h as i32);
            assert!((s.width() as f32 / s.height() as f32 - 4.0 / 3.0).abs() < 0.03);
        }
    }

    #[test]
    fn fit_aspect_in_centers_a_43_rect() {
        // A wide area: 4:3 fills the height, centered horizontally.
        let r = fit_aspect_in(Rect::new(0, 0, 800, 300), 4.0 / 3.0);
        assert_eq!(r.height(), 300);
        assert_eq!(r.width(), 400);
        assert_eq!(r.x(), 200);
        assert_eq!(r.y(), 0);
        // A tall area: 4:3 fills the width instead.
        let r = fit_aspect_in(Rect::new(0, 0, 400, 900), 4.0 / 3.0);
        assert_eq!(r.width(), 400);
        assert_eq!(r.height(), 300);
        assert_eq!(r.y(), 300);
    }

    #[test]
    fn wrapped_height_counts_lines() {
        let row = GLYPH_H as i32 + 2; // one line's advance at scale 1
        assert_eq!(wrapped_height(90, 1, ""), 0);
        // 90px / 9px advance = 10 cols. "hello world" -> "hello" + " world"
        // = 11 > 10, so two lines.
        assert_eq!(wrapped_height(90, 1, "hello world"), 2 * row);
        // Fits on one line.
        assert_eq!(wrapped_height(90, 1, "hello you"), row);
        // A single word longer than the line is hard-split.
        assert_eq!(wrapped_height(90, 1, &"x".repeat(25)), 3 * row);
    }

    #[test]
    fn atlas_char_traduz_o_que_o_atlas_nao_tem() {
        use super::{atlas_char, glyph_index};
        // pontuação tipográfica e setas viram o ASCII mais próximo — nada de
        // "?" na copy (plan revision: "corrigir copy com ?")
        assert_eq!(atlas_char('—'), '-');
        assert_eq!(atlas_char('–'), '-');
        assert_eq!(atlas_char('•'), '-');
        assert_eq!(atlas_char('…'), '.');
        assert_eq!(atlas_char('←'), '<');
        assert_eq!(atlas_char('→'), '>');
        assert_eq!(atlas_char('↑'), '^');
        assert_eq!(atlas_char('↓'), 'v');
        assert_eq!(atlas_char('‘'), '\'');
        assert_eq!(atlas_char('“'), '"');
        assert_eq!(atlas_char('\u{3000}'), ' ');
        // full-width é o espelho ASCII do bloco U+FF01..U+FF5E
        assert_eq!(atlas_char('Ａ'), 'A');
        assert_eq!(atlas_char('１'), '1');
        // o Latin-1 que o atlas TEM passa intocado — acento usa o glifo real
        assert_eq!(atlas_char('ç'), 'ç');
        assert_eq!(atlas_char('Õ'), 'Õ');
        // e o que não tem tradução cai no '?' de sempre, desenhável
        assert_eq!(glyph_index('—'), glyph_index('-'));
        assert_ne!(glyph_index('—'), glyph_index('?'));
        assert_eq!(glyph_index('⌘'), glyph_index('?'));
    }
}

#[cfg(test)]
mod canvas_rect_tests {
    use super::cabinet_canvas_rect;

    #[test]
    fn deck_and_16x9_displays_fill_natively() {
        // Steam Deck 1280x800 (16:10): the canvas fills the display — no
        // letterbox bars (plan revision: melhor experiencia no Deck).
        assert_eq!(
            cabinet_canvas_rect(1280, 800),
            sdl3::rect::Rect::new(0, 0, 1280, 800)
        );
        // 16:9 TVs/monitors: unchanged, fills exactly.
        assert_eq!(
            cabinet_canvas_rect(1920, 1080),
            sdl3::rect::Rect::new(0, 0, 1920, 1080)
        );
        assert_eq!(
            cabinet_canvas_rect(1280, 720),
            sdl3::rect::Rect::new(0, 0, 1280, 720)
        );
    }

    #[test]
    fn ultrawide_keeps_the_16x9_letterbox() {
        // 3440x1440 (21:9): 16:9 canvas centered, side bars.
        let r = cabinet_canvas_rect(3440, 1440);
        assert_eq!((r.width(), r.height()), (2560, 1440));
        assert_eq!(r.x(), 440);
        assert_eq!(r.y(), 0);
    }

    #[test]
    fn shapes_outside_the_band_clamp_to_it() {
        // 4:3 display: clamps to 16:10 (narrower pillarbox than 16:9).
        let r = cabinet_canvas_rect(1280, 1024);
        assert_eq!((r.width(), r.height()), (1280, 800));
        assert_eq!(r.y(), 112);
        // 3:2 (Surface): clamps to 16:10 as well.
        let r = cabinet_canvas_rect(1500, 1000);
        assert_eq!((r.width(), r.height()), (1500, 938));
        assert_eq!(r.y(), 31);
    }
}

/// Quadros estéreo ainda na fila de um stream opcional.
fn a_queued(a: &Option<AudioOut>) -> usize {
    a.as_ref().map_or(0, |a| a.queued_frames())
}

/// `PSX_XPERIENCE_DEBUG_COMPOSITE`, lido uma vez (era um `getenv` com
/// alocação a cada quadro apresentado).
fn debug_composite_path() -> Option<&'static str> {
    static P: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    P.get_or_init(|| std::env::var("PSX_XPERIENCE_DEBUG_COMPOSITE").ok())
        .as_deref()
}
