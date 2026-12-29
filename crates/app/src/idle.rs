//! The idle/root screen: TV off, no game loaded — the app's home state, and
//! also literally the "cartridge ejected" screen (plan revision: one screen,
//! not two — startup, backing out of the shelf, and ejecting a game all land
//! here). In place of a game's logo/cartridge art there's the console's own
//! brand logo (`assets/console.png`, optional) and an "Inserir cartucho"
//! button; "Configurações" sits in the panel's footer. This is the outermost
//! screen now: a gamepad's Back button here, same as closing the window,
//! ends the app (plan revision: mouse/gamepad only, no keyboard shortcuts).
//!
//! First-run setup (plan revision: "ao abrir pela primeira vez e não ter o
//! DAT, o PCSX Rearmed — abrir dentro da tv o aviso para baixar os dois arquivos,
//! com o botão para baixar"): when either the PCSX Rearmed core or the
//! `nointro.dat` is missing, the TV shows a full setup screen with a
//! download button for each, before the usual idle panel. Updates (plan
//! revision: "quando tiver update do app ou do PCSX Rearmed não mostrar mais a
//! tela cheia e sim um icone verde no nameplate do lado de cada um") are no
//! longer a modal — the startup check's result lights a green dot in the
//! chin, next to the app's and the core's version lines.

use polystnx_platform::tr;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use std::sync::mpsc;

use anyhow::Result;
use polystnx_platform::{
    kit, Cabinet, MenuMode, MenuNav, PadFocus, PanelButton, Platform, Rect, Screen, TvControl, Ui,
    UpdateArrow, WindowButton,
};

use crate::core_update::{self, CoreUpdateMsg};
use crate::update_check::UpdateNotice;

const SETUP_BG: kit::Rgb = kit::hex(0x15120f);
/// O verde do que já está pronto.
const DONE: kit::Rgb = kit::hex(0x6fe08a);

/// The screen's resting static level — startup and "Esc on the shelf" have no
/// prior game to inherit a level from, so they use this (same dim hiss the
/// console settles on after powering off, `runner::OFF_STATIC_LEVEL`).
pub const RESTING_STATIC: f32 = crate::runner::OFF_STATIC_LEVEL;

/// What the player did on the idle screen.
pub enum IdleExit {
    /// Window closed / Cmd-Q, or Esc — this is the root screen, so both end
    /// the app.
    Quit,
    /// "Inserir cartucho" confirmed (Enter/gamepad) or clicked.
    OpenShelf,
    /// "Configurações" clicked — the only way into settings from here (no
    /// keyboard shortcut, mouse/gamepad only).
    OpenSettings,
    /// "Dev" clicked — the dev-mode button that only exists once the Konami
    /// code has been entered on this screen (plan revision: "ultra secreto").
    OpenDev,
}

/// Os botões da tela de primeira abertura, na ordem do foco do controle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetupButton {
    Core,
    Dat,
    Bios,
    Continue,
}

const SETUP_ORDER: [SetupButton; 4] = [
    SetupButton::Core,
    SetupButton::Dat,
    SetupButton::Bios,
    SetupButton::Continue,
];

/// As linhas de download e o "continuar", nas medidas do vidro (846 de
/// largura) — a mesma conta para desenhar e para o clique.
fn setup_box(b: SetupButton) -> kit::Box4 {
    match b {
        SetupButton::Core => (133.0, 190.0, 580.0, 70.0),
        SetupButton::Dat => (133.0, 270.0, 580.0, 70.0),
        SetupButton::Bios => (133.0, 350.0, 580.0, 70.0),
        SetupButton::Continue => (293.0, 448.0, 260.0, 50.0),
    }
}

/// `x`, `y` nos pontos do vidro, que tem `w` de largura.
fn hit_setup_button(w: u32, x: i32, y: i32) -> Option<SetupButton> {
    let k = kit::GLASS_W / w.max(1) as f32;
    let (x, y) = (x as f32 * k, y as f32 * k);
    SETUP_ORDER.into_iter().find(|b| {
        let (bx, by, bw, bh) = setup_box(*b);
        x >= bx && y >= by && x < bx + bw && y < by + bh
    })
}

/// Download state for one setup button — `label` carries the live progress
/// /failure text, `rx` is `Some` while the worker thread runs.
struct Download {
    label: String,
    rx: Option<mpsc::Receiver<CoreUpdateMsg>>,
    done: bool,
    /// The last run failed (`label` tem o motivo) — o idle usa para manter
    /// o status visível e a seta verde acesa para tentar de novo.
    failed: bool,
}

impl Download {
    fn idle(label: &str) -> Self {
        Self {
            label: label.to_string(),
            rx: None,
            done: false,
            failed: false,
        }
    }

    /// Começa o download do núcleo numa thread (o idle drena o canal a cada
    /// quadro). Sem build automática para este sistema, deixa só o aviso.
    fn start_core(&mut self) {
        match core_update::core_download_url() {
            Some(url) => {
                let (tx, rx) = mpsc::channel();
                let dest = crate::dirs::core_dir();
                std::thread::spawn(move || core_update::download_and_install(&url, &dest, &tx));
                self.rx = Some(rx);
                self.done = false;
                self.failed = false;
                self.label = tr!("downloading...", "baixando...").to_string();
            }
            None => {
                self.label = tr!(
                    "no build for this system",
                    "sem versão pronta para este sistema"
                )
                .to_string()
            }
        }
    }

    /// Drain the worker's channel, if one is wired up — the same pump
    /// `idle::run` used to inline for the core alone.
    fn pump(&mut self) {
        let Some(rx) = &self.rx else { return };
        match rx.try_recv() {
            Ok(CoreUpdateMsg::Progress { downloaded, total }) => {
                let mb = downloaded as f64 / 1_048_576.0;
                self.label = match total {
                    Some(t) => tr!(
                        format!("downloading... {mb:.1}/{:.1} MB", t as f64 / 1_048_576.0),
                        format!("baixando... {mb:.1}/{:.1} MB", t as f64 / 1_048_576.0)
                    ),
                    None => tr!(
                        format!("downloading... {mb:.1} MB"),
                        format!("baixando... {mb:.1} MB")
                    ),
                };
            }
            Ok(CoreUpdateMsg::Done) => {
                self.done = true;
                self.rx = None;
                self.failed = false;
                self.label = tr!("installed", "instalado").to_string();
            }
            Ok(CoreUpdateMsg::Failed(e)) => {
                self.label = tr!(
                    format!("could not update the core: {e}"),
                    format!("falha ao atualizar o núcleo: {e}")
                );
                self.rx = None;
                self.failed = true;
            }
            Err(TryRecvError::Disconnected) => self.rx = None,
            Err(TryRecvError::Empty) => {}
        }
    }
}

/// O manual do console (plan revision: "fazer um botao em cima das
/// configurações na tela inicial para visualizar esse pdf"), um por
/// idioma — gerados por
/// `examples/gen_console_manual.rs`.
const CONSOLE_MANUAL: &[u8] = include_bytes!("../assets/console-manual-pt.pdf");
const CONSOLE_MANUAL_KEY: &str = "console-manual-pt";

/// O leitor do manual do console aberto no tubo — o mesmo leitor dos
/// manuais da estante (`shelf::draw_manual_view`): páginas renderizadas sob
/// demanda por um worker, que vivem como texturas sob `key`.
struct ConsoleManual {
    /// A chave das texturas das páginas (o "sha1" do leitor da estante) —
    /// uma por idioma, para a troca de idioma não reaproveitar páginas.
    key: &'static str,
    pages: usize,
    page: usize,
    /// O worker não conseguiu abrir o PDF (morreu sem dizer quantas
    /// páginas tem) — a tela avisa em vez de ficar "abrindo" para sempre.
    failed: bool,
    requested: std::collections::HashSet<usize>,
    rx: Receiver<crate::manual::ManualEv>,
    tx: mpsc::Sender<usize>,
    rects: crate::shelf::ManualRects,
}

impl ConsoleManual {
    /// Grava o PDF do idioma corrente na pasta temporária (o renderizador
    /// lê de arquivo) e sobe o worker. `None` = não deu para gravar.
    fn open() -> Option<Self> {
        let (key, bytes) = (CONSOLE_MANUAL_KEY, CONSOLE_MANUAL);
        // Na pasta do app, não no temp: no Linux o `/tmp` é compartilhado e
        // um arquivo de mesmo nome e tamanho deixado por outro usuário seria
        // aberto pelo renderizador de PDF.
        let dir = crate::dirs::app_root().join("cache");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{key}.pdf"));
        // Já gravado numa abertura anterior (mesmo tamanho): não regrava os
        // alguns MB na thread de UI a cada clique.
        let fresh = std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64);
        if !fresh {
            if let Err(e) = std::fs::write(&path, bytes) {
                log::warn!("console manual: writing {}: {e}", path.display());
                return None;
            }
        }
        let (ev_tx, rx) = mpsc::channel();
        let (tx, req_rx) = mpsc::channel::<usize>();
        std::thread::spawn(move || {
            let pages = match crate::manual::page_count(&path) {
                Ok(n) => n,
                Err(e) => {
                    log::warn!("console manual: {e}");
                    return;
                }
            };
            let _ = ev_tx.send(crate::manual::ManualEv::Ready {
                sha1: key.to_string(),
                pages,
            });
            for page in req_rx {
                let (w, h, rgba) = match crate::manual::render_page(&path, page, 2048) {
                    Ok(Some(img)) => (img.w, img.h, img.rgba),
                    _ => (0, 0, Vec::new()),
                };
                let _ = ev_tx.send(crate::manual::ManualEv::Page {
                    sha1: key.to_string(),
                    page,
                    w,
                    h,
                    rgba,
                });
            }
        });
        Some(Self {
            key,
            pages: 0,
            page: 1,
            failed: false,
            requested: std::collections::HashSet::new(),
            rx,
            tx,
            rects: (
                Rect::new(0, 0, 1, 1),
                Rect::new(0, 0, 1, 1),
                Rect::new(0, 0, 1, 1),
            ),
        })
    }

    /// Eventos do worker (contagem e páginas viram texturas) e o pedido da
    /// página corrente e da seguinte assim que faltam.
    fn poll(&mut self, cab: &mut Cabinet) {
        loop {
            let ev = match self.rx.try_recv() {
                Ok(ev) => ev,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.failed = self.pages == 0;
                    break;
                }
            };
            match ev {
                crate::manual::ManualEv::Ready { pages, .. } => self.pages = pages,
                crate::manual::ManualEv::Page {
                    page, w, h, rgba, ..
                } => {
                    if w > 0 {
                        cab.set_image(crate::shelf::manual_page_id(self.key, page), w, h, &rgba);
                    } else {
                        log::warn!("console manual: page {page} didn't render");
                    }
                }
            }
        }
        for page in [self.page, self.page + 1] {
            // Página já em textura (de uma abertura anterior): não renderiza
            // de novo.
            if self.pages > 0
                && page <= self.pages
                && !cab.has_image(crate::shelf::manual_page_id(self.key, page))
                && self.requested.insert(page)
            {
                let _ = self.tx.send(page);
            }
        }
    }

    fn prev(&mut self) {
        self.page = self.page.saturating_sub(1).max(1);
    }

    fn next(&mut self) {
        if self.page < self.pages {
            self.page += 1;
        }
    }
}

/// Um alvo do foco do controle na tela inicial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleFocus {
    Panel(PanelButton),
    Arrow(UpdateArrow),
    /// Um botão físico do queixo da TV — sem eles, quem só tem controle não
    /// liga a TV, não mexe no volume nem abre o menu de imagem.
    Tv(TvControl),
}

/// Os botões da TV que o controle percorre, na ordem em que aparecem no
/// queixo (da esquerda para a direita).
const TV_FOCUS: [TvControl; 4] = [
    TvControl::VolDown,
    TvControl::VolUp,
    TvControl::Menu,
    TvControl::Power,
];

/// Os alvos que o controle percorre, em ordem: botões do painel (em ordem
/// de leitura), as setas verdes de update e, por último, os botões da TV.
/// `drawn` é a lista de botões que o painel desenhou no último quadro.
fn idle_items(drawn: &[PanelButton], app_update: bool, core_stale: bool) -> Vec<IdleFocus> {
    let mut v: Vec<IdleFocus> = drawn
        .iter()
        .filter(|b| {
            matches!(
                b,
                PanelButton::Insert
                    | PanelButton::Settings
                    | PanelButton::ConsoleManual
                    | PanelButton::Dev
                    | PanelButton::CoreDownload
            )
        })
        .map(|b| IdleFocus::Panel(*b))
        .collect();
    if app_update {
        v.push(IdleFocus::Arrow(UpdateArrow::App));
    }
    if core_stale {
        v.push(IdleFocus::Arrow(UpdateArrow::Core));
    }
    v.extend(TV_FOCUS.map(IdleFocus::Tv));
    v
}

/// O foco efetivo: o escolhido, se ainda existe; senão o padrão — "Estante
/// de games", ou o download do núcleo quando falta, ou o primeiro da lista.
fn resolve_focus(items: &[IdleFocus], chosen: Option<IdleFocus>) -> IdleFocus {
    if let Some(f) = chosen.filter(|f| items.contains(f)) {
        return f;
    }
    [
        IdleFocus::Panel(PanelButton::Insert),
        IdleFocus::Panel(PanelButton::CoreDownload),
    ]
    .into_iter()
    .find(|f| items.contains(f))
    .or_else(|| items.first().copied())
    .unwrap_or(IdleFocus::Tv(TvControl::Power))
}

/// Passo do foco: Cima/Esquerda para trás, Baixo/Direita para frente, com
/// volta nas pontas.
fn step_focus(items: &[IdleFocus], cur: IdleFocus, forward: bool) -> IdleFocus {
    let n = items.len().max(1);
    let at = items.iter().position(|f| *f == cur).unwrap_or(0);
    items[if forward {
        (at + 1) % n
    } else {
        (at + n - 1) % n
    }]
}

/// Run the idle screen until the player opens the shelf or quits.
/// `static_level` is the signal-off snow to show — the steady dim hiss at
/// startup or after Esc on the shelf, or whatever level a just-ejected game
/// settled on (already steady by the time Eject fires, so no extra fade is
/// needed here either way). `notice_rx` is the startup update-check's
/// channel — `None` once the check has reported (its result went straight
/// to the nameplate's green dots) or found nothing.
pub fn run(
    plat: &mut Platform,
    cab: &mut Cabinet,
    static_level: f32,
    notice_rx: &mut Option<Receiver<UpdateNotice>>,
    core_installed: bool,
    dat_installed: bool,
    bios_installed: bool,
) -> Result<IdleExit> {
    // Whatever game was loaded before (if any) is gone now — without this the
    // panel keeps showing its stale logo/commands instead of the "Inserir
    // cartucho" button, and there'd be nothing to click.
    cab.clear_panel();
    crate::console_art::load_brand_images(cab);
    // The idle screen is where this app spends most of its life — pace it
    // (it used to spin unthrottled, redrawing 60fps+ of static forever).
    let frame = crate::runner::UI_FRAME;
    let mut next = Instant::now() + frame;
    let mut frames_log = 0u64;

    // First-run setup (plan revision: see module docs): the TV shows the
    // two download buttons until the player hits "continuar". After that
    // the plain idle panel takes over (with the old core prompt if the
    // core is still missing).
    let mut setup = core_missing_at_start(core_installed, dat_installed, bios_installed);
    let mut core = Download::idle("");
    if core_installed {
        core.done = true;
        core.label = tr!("installed", "instalado").to_string();
    }
    let mut dat = Download::idle("");
    // A BIOS: o label do botão na tela de setup ("instalada" quando o
    // any_installed acha uma .bin utilizável em bios/).
    let mut bios_installed = bios_installed;
    let mut bios_label = if bios_installed {
        tr!("installed", "instalada").to_string()
    } else {
        tr!("not found", "não encontrada").to_string()
    };
    // Por onde o controle começa: o primeiro que ainda falta.
    let mut setup_focus = if !core_installed {
        SetupButton::Core
    } else if !dat_installed {
        SetupButton::Dat
    } else {
        SetupButton::Bios
    };
    if dat_installed {
        dat.done = true;
        dat.label = tr!("installed", "instalado").to_string();
    }
    let mut core_missing = !core_installed;
    // Feedback do download do núcleo na seta verde (plan revision: "cliquei
    // no icone verde de update do nucleo mas nao abriu nada"): a confirmação
    // fica alguns segundos no painel depois que instala.
    let mut core_ok_until: Option<Instant> = None;
    // O foco do controle na tela inicial e se a legenda já foi mostrada.
    let mut idle_focus: Option<IdleFocus> = None;
    // O manual do console aberto no tubo, se estiver.
    let mut console_manual: Option<ConsoleManual> = None;
    let mut legend_shown = false;
    // Updates (plan revision: "ao clicar no icone verde de atualizar"):
    // o notice é GUARDADO (o changelog/asset o leitor da tela usa), a
    // aba de update do app abre a tela com changelog + botão, e o core
    // baixa na hora. `core_stale` controla a seta até o download valer.
    let mut app_update: Option<crate::update_check::AppUpdate> = None;
    let mut core_stale = false;
    let mut update_view: Option<crate::update_check::AppUpdate> = None;
    let mut update_rx: Option<Receiver<Result<String, String>>> = None;
    let mut update_progress_rx: Option<Receiver<u32>> = None;
    let mut update_pct: Option<u32> = None;
    let mut update_status = String::new();
    let mut update_rects = (Rect::new(0, 0, 1, 1), Rect::new(0, 0, 1, 1));

    loop {
        let core_was_done = core.done;
        core.pump();
        dat.pump();
        // A core download just finished (setup screen or panel button) —
        // rebuild the nameplate right away, so the PCSX Rearmed line appears
        // without waiting for the player to leave this screen.
        if core.done && !core_was_done {
            let p = core_update::default_core_path();
            cab.set_nameplate(&core_update::nameplate_text(p.as_deref()));
            // O app reconhece a nova versão na hora — e a seta do core
            // apaga (o meta do install já vale para o próximo arranque).
            if core_stale {
                core_stale = false;
                cab.set_nameplate_updates(app_update.is_some(), false);
            }
            core_ok_until = Some(Instant::now() + Duration::from_secs(4));
        }
        if core.rx.is_none() && core.done {
            core_missing = false;
        }
        if let Some(rx) = notice_rx.as_ref() {
            match rx.try_recv() {
                // Updates aren't a modal anymore (plan revision) — the
                // result just lights the green dots in the nameplate: line
                // 0 for the app, line 1 for the core.
                Ok(n) => {
                    cab.set_nameplate_updates(n.app_update.is_some(), n.core_stale);
                    app_update = n.app_update;
                    core_stale = n.core_stale;
                    *notice_rx = None;
                }
                Err(TryRecvError::Disconnected) => *notice_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        // Download do update do app em andamento: percentual vivo e o
        // final ("será atualizado ao reiniciar") no rótulo da tela.
        while let Some(rx) = update_progress_rx.take() {
            match rx.try_recv() {
                Ok(pct) => {
                    update_pct = Some(pct);
                    update_status = tr!(
                        format!("downloading... {pct}%"),
                        format!("baixando... {pct}%")
                    );
                    update_progress_rx = Some(rx);
                    break;
                }
                Err(TryRecvError::Empty) => {
                    update_progress_rx = Some(rx);
                    break;
                }
                Err(TryRecvError::Disconnected) => {}
            }
        }
        if let Some(rx) = &update_rx {
            match rx.try_recv() {
                Ok(Ok(file)) => {
                    update_status = tr!(
                        format!("{file} downloaded: it installs when you restart the app"),
                        format!("{file} baixado — será atualizado ao reiniciar o app")
                    );
                    update_pct = None;
                    update_rx = None;
                }
                Ok(Err(e)) => {
                    update_status = tr!(format!("failed: {e}"), format!("falhou: {e}"));
                    update_rx = None;
                }
                Err(TryRecvError::Disconnected) => update_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        let m = plat.poll_menu(MenuMode::Nav);
        frames_log += 1;
        if m.quit {
            return Ok(IdleExit::Quit);
        }
        // O código Konami (↑↑↓↓←→←→BA — teclado ou controle) completa aqui:
        // religa o devmode da sessão e o painel passa a mostrar o botão "Dev"
        // acima do "Configurações" (plan revision: "ultra secreto"). Nada na
        // tela denuncia a escuta — sem flash, sem som; o log só sai no
        // stderr de quem rodou pelo terminal.
        if m.konami {
            cab.set_dev_mode(true);
            log::info!("devmode: on");
        }

        if setup {
            if frames_log.is_multiple_of(120) {
                log::info!("setup ativo (frames {frames_log})");
            }
            let mut dismiss = false;
            let mut act: Option<SetupButton> = None;
            if let Some((x, y)) = m.click {
                let (ox, oy) = cab.window_to_output(x, y);
                cab.try_tv_click(ox, oy);
                if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                    return Ok(IdleExit::Quit);
                }
                // O hit_screen_point desfaz a curva do tubo antes do teste.
                let (w, _) = cab.glass_size();
                act = cab
                    .hit_screen_point(ox, oy)
                    .and_then(|(sx, sy)| hit_setup_button(w, sx, sy));
                if let Some(b) = act {
                    setup_focus = b;
                }
            }
            let at = SETUP_ORDER
                .iter()
                .position(|b| *b == setup_focus)
                .unwrap_or(0);
            for nav in &m.nav {
                match nav {
                    MenuNav::Up => setup_focus = SETUP_ORDER[at.saturating_sub(1)],
                    MenuNav::Down => setup_focus = SETUP_ORDER[(at + 1).min(3)],
                    MenuNav::Confirm => act = Some(setup_focus),
                    MenuNav::Start => act = Some(SetupButton::Continue),
                    MenuNav::Back => return Ok(IdleExit::Quit),
                    _ => {}
                }
            }
            match act {
                Some(SetupButton::Core) if core.rx.is_none() && !core.done => core.start_core(),
                Some(SetupButton::Dat) if dat.rx.is_none() && !dat.done => {
                    let (tx, rx) = mpsc::channel();
                    let dest = crate::dat_update::dat_path();
                    std::thread::spawn(move || crate::dat_update::download_and_install(&dest, &tx));
                    dat.rx = Some(rx);
                }
                // BIOS: re-varre a pasta bios/ (o usuário pode ter soltado o
                // SCPH*.BIN lá agora) — o continuar só libera com uma BIOS
                // utilizável.
                Some(SetupButton::Bios) => {
                    bios_installed = crate::bios::any_installed(&crate::dirs::bios_dir());
                    bios_label = if bios_installed {
                        tr!("installed", "instalada").to_string()
                    } else {
                        tr!("not found", "não encontrada").to_string()
                    };
                }
                Some(SetupButton::Continue) if bios_installed => dismiss = true,
                Some(SetupButton::Continue) => cab.push_osd(
                    &[
                        tr!("NO BIOS", "FALTA A BIOS"),
                        tr!("put SCPH*.BIN in bios/", "coloque o SCPH*.BIN em bios/"),
                    ],
                    Duration::from_secs(4),
                ),
                _ => {}
            }
            if dismiss {
                setup = false;
            } else {
                let view = SetupView {
                    core: (&core.label, core.done, core.rx.is_some()),
                    dat: (&dat.label, dat.done, dat.rx.is_some()),
                    bios: (&bios_label, bios_installed),
                    focus: plat.last_input_was_pad().then_some(setup_focus),
                };
                let render = |d: &mut Screen| draw_setup(d, &view);
                cab.frame_idle_2d(SETUP_BG, render);
                crate::runner::pace_ui(&mut next, frame, plat, cab);
                continue;
            }
            // Just dismissed: the same click/Confirm that dismissed the
            // setup screen must not also land on the idle panel below —
            // give it a frame of its own.
            cab.set_idle_core_prompt(core_missing.then_some(tr!(
                "Download the PCSX Rearmed core",
                "Baixar núcleo PCSX Rearmed"
            )));
            crate::runner::pace_ui(&mut next, frame, plat, cab);
            continue;
        }

        cab.set_idle_core_prompt(core_missing.then_some(tr!(
            "Download the PCSX Rearmed core",
            "Baixar núcleo PCSX Rearmed"
        )));

        // Manual do console aberto: dono do tubo (‹/› viram página,
        // voltar/Back fecha) — com a TV ligada ou não, como as
        // Configurações.
        if let Some(man) = console_manual.as_mut() {
            let mut close = false;
            for nav in &m.nav {
                match nav {
                    MenuNav::Left | MenuNav::PageUp => man.prev(),
                    MenuNav::Right | MenuNav::PageDown => man.next(),
                    MenuNav::Back => close = true,
                    _ => {}
                }
            }
            if let Some((x, y)) = m.click {
                let (ox, oy) = cab.window_to_output(x, y);
                if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                    return Ok(IdleExit::Quit);
                }
                if cab.hit_panel_button(ox, oy) == Some(PanelButton::ConsoleManual) {
                    close = true;
                }
                if let Some((sx, sy)) = cab.hit_screen_point(ox, oy) {
                    let (prev, next, voltar) = man.rects;
                    if prev.contains_point((sx, sy)) {
                        man.prev();
                    } else if next.contains_point((sx, sy)) {
                        man.next();
                    } else if voltar.contains_point((sx, sy)) {
                        close = true;
                    }
                }
            }
            if close {
                console_manual = None;
            } else {
                man.poll(cab);
                let ready = cab.has_image(crate::shelf::manual_page_id(man.key, man.page));
                let (key, page, pages, failed) = (man.key, man.page, man.pages, man.failed);
                let mut rects = man.rects;
                let render = |d: &mut Screen| {
                    rects = crate::shelf::draw_manual_view(d, key, page, pages, ready, failed);
                };
                cab.frame_idle_2d(SETUP_BG, render);
                man.rects = rects;
                crate::runner::pace_ui(&mut next, frame, plat, cab);
                continue;
            }
        }

        // Tela de update do app aberta: dona do tubo (changelog + botão).
        if update_view.is_some() {
            let (upt_tag, upt_body, asset_url) = {
                let u = update_view.as_ref().expect("checado acima");
                (u.tag.clone(), u.changelog.clone(), u.asset_url.clone())
            };
            let mut start = false;
            for nav in &m.nav {
                match nav {
                    MenuNav::Back if update_rx.is_none() => update_view = None,
                    MenuNav::Confirm => start = true,
                    _ => {}
                }
            }
            if let Some((x, y)) = m.click {
                let (ox, oy) = cab.window_to_output(x, y);
                cab.try_tv_click(ox, oy);
                if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                    return Ok(IdleExit::Quit);
                }
                if let Some((sx, sy)) = cab.hit_screen_point(ox, oy) {
                    let (btn, voltar) = update_rects;
                    if voltar.contains_point((sx, sy)) {
                        update_view = None;
                    } else if btn.contains_point((sx, sy)) {
                        start = true;
                    }
                }
            }
            // Já baixado: nada a repetir até reiniciar.
            let pending =
                update_rx.is_none() && !update_status.contains(tr!("downloaded", "baixado"));
            if let Some(asset) = asset_url.filter(|_| start && pending && update_view.is_some()) {
                // "Atualizar": baixa o asset da plataforma para o
                // diretório de updates — o arranque seguinte aplica
                // (plan revision: "avisar que sera atualizado ao
                // reiniciar").
                let (tx, rx) = mpsc::channel();
                let (ptx, prx) = mpsc::channel();

                let dest = crate::dirs::update_dir();
                std::thread::spawn(move || {
                    let result =
                        crate::update_check::download_asset(&asset, &dest, &ptx).map(|p| {
                            p.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned()
                        });
                    let _ = tx.send(result);
                });
                update_rx = Some(rx);
                update_progress_rx = Some(prx);
                update_pct = None;
                update_status = tr!("downloading...", "baixando...").to_string();
            }
            let busy = update_rx.is_some();
            let status = update_status.clone();
            let render = |d: &mut Screen| {
                update_rects = draw_update_view(d, &upt_tag, &upt_body, &status, busy, update_pct);
            };
            cab.frame_idle_2d(SETUP_BG, render);
            crate::runner::pace_ui(&mut next, frame, plat, cab);
            continue;
        }

        if let Some((x, y)) = m.click {
            let (ox, oy) = cab.window_to_output(x, y);
            cab.try_tv_click(ox, oy);
            if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                return Ok(IdleExit::Quit);
            }
            // Setas verdes do nameplate (plan revision): app abre a tela
            // de changelog; core baixa e instala na hora.
            match cab.hit_update_arrow(ox, oy) {
                Some(UpdateArrow::App) if app_update.is_some() => {
                    update_view = app_update.clone();
                    update_status.clear();
                }
                Some(UpdateArrow::Core) if core_stale && core.rx.is_none() => core.start_core(),
                _ => {}
            }
            match cab.hit_panel_button(ox, oy) {
                // Sem o PCSX Rearmed instalado (plan revision: "só desative o
                // botão de config e de inserir cartucho se o usuário não
                // baixou o PCSX Rearmed") — os dois ficam inertes; o painel
                // oferece o download do core no lugar.
                Some(PanelButton::Insert) if !core_missing => return Ok(IdleExit::OpenShelf),
                Some(PanelButton::Settings) if !core_missing => return Ok(IdleExit::OpenSettings),
                // O botão só existe com o devmode ligado (só o painel o
                // desenha), mas o gate fica explícito: sem devmode, cliques
                // fantasmas não abrem nada.
                Some(PanelButton::Dev) if cab.dev_mode() => return Ok(IdleExit::OpenDev),
                // O manual do console não depende do núcleo — é só leitura.
                Some(PanelButton::ConsoleManual) => console_manual = ConsoleManual::open(),
                Some(PanelButton::CoreDownload) if core.rx.is_none() => core.start_core(),
                // Already downloading? The click is ignored until the
                // worker reports Done/Failed.
                Some(PanelButton::CoreDownload) => {}
                _ => {}
            }
        }
        // O controle na tela inicial: d-pad passeia pelos botões do painel,
        // pelas setas de update e pelos botões da TV (anel azul); A ativa
        // o foco; B sai.
        let items = idle_items(&cab.panel_button_list(), app_update.is_some(), core_stale);
        let mut focus = resolve_focus(&items, idle_focus);
        for nav in m.nav {
            match nav {
                MenuNav::Up | MenuNav::Left => {
                    focus = step_focus(&items, focus, false);
                    idle_focus = Some(focus);
                }
                MenuNav::Down | MenuNav::Right => {
                    focus = step_focus(&items, focus, true);
                    idle_focus = Some(focus);
                }
                // Without the core there's nowhere to go but out — the panel
                // buttons are inert (same gate as the clicks above); the TV
                // buttons and Back still work.
                MenuNav::Confirm => match focus {
                    IdleFocus::Tv(c) => cab.apply_tv_control(c),
                    IdleFocus::Panel(PanelButton::Insert) if !core_missing => {
                        return Ok(IdleExit::OpenShelf)
                    }
                    IdleFocus::Panel(PanelButton::Settings) if !core_missing => {
                        return Ok(IdleExit::OpenSettings)
                    }
                    IdleFocus::Panel(PanelButton::Dev) if cab.dev_mode() => {
                        return Ok(IdleExit::OpenDev)
                    }
                    IdleFocus::Panel(PanelButton::ConsoleManual) => {
                        console_manual = ConsoleManual::open()
                    }
                    IdleFocus::Panel(PanelButton::CoreDownload) if core.rx.is_none() => {
                        core.start_core()
                    }
                    IdleFocus::Arrow(UpdateArrow::App) if app_update.is_some() => {
                        update_view = app_update.clone();
                        update_status.clear();
                    }
                    IdleFocus::Arrow(UpdateArrow::Core) if core_stale && core.rx.is_none() => {
                        core.start_core()
                    }
                    _ => {}
                },
                // O atalho que o painel mostra ao lado de "Configurações".
                MenuNav::Start if !core_missing => return Ok(IdleExit::OpenSettings),
                MenuNav::Back => return Ok(IdleExit::Quit),
                _ => {}
            }
        }
        // O anel só aparece para quem está usando o controle; a primeira vez
        // acende a legenda dos botões no OSD do queixo.
        if plat.last_input_was_pad() {
            if items.contains(&focus) {
                cab.set_pad_focus(Some(match focus {
                    IdleFocus::Panel(b) => PadFocus::Panel(b),
                    IdleFocus::Arrow(a) => PadFocus::Arrow(a),
                    IdleFocus::Tv(c) => PadFocus::Tv(c),
                }));
            }
            if !legend_shown {
                legend_shown = true;
                cab.push_osd(
                    &[
                        tr!("D-pad chooses   A confirms", "D-pad escolhe   A confirma"),
                        tr!("B quits", "B sai"),
                    ],
                    Duration::from_secs(6),
                );
            }
        }
        // A seta verde do núcleo não abre tela nenhuma: o download roda em
        // segundo plano, e o painel mostra o andamento (plan revision:
        // "cliquei no icone verde de update do nucleo mas nao abriu nada").
        let core_status = if core.rx.is_some() || core.failed {
            Some(core.label.clone())
        } else if let Some(until) = core_ok_until {
            (Instant::now() < until).then(|| tr!("Core updated.", "Núcleo atualizado.").to_string())
        } else {
            None
        };
        cab.set_core_status(core_status.as_deref());
        cab.present_static(static_level);
        crate::runner::pace_ui(&mut next, frame, plat, cab);
    }
}

/// A tela de atualização do app: o que mudou, o andamento do download e os
/// botões "Atualizar" e "Voltar". Devolve os dois, nessa ordem.
fn draw_update_view(
    d: &mut Screen,
    tag: &str,
    changelog: &str,
    status: &str,
    busy: bool,
    pct: Option<u32>,
) -> (Rect, Rect) {
    let mut p = d.pen(kit::GLASS_W);
    let (x, w) = (70.0, 706.0);
    p.caption(x, 44.0, tr!("Update", "Atualização"));
    let title = Ui::new(27.0, kit::INK).bold();
    p.text(x, 61.0, title, &format!("PolystnX {tag}"));

    // O texto vem em markdown do GitHub: títulos em negrito, itens com
    // marcador e as outras marcas fora.
    const LINE: f32 = 21.0;
    const ROOM: usize = 17;
    let body = Ui::new(14.0, kit::hex(0xd3cdc4));
    let head = Ui::new(14.0, kit::INK).semi();
    let mut lines: Vec<(Ui, f32, String)> = Vec::new();
    for raw in changelog.lines() {
        let raw = raw.trim();
        let clean: String = raw.chars().filter(|c| !matches!(c, '*' | '`')).collect();
        let (st, dx, text) = match raw.chars().next() {
            None => continue,
            Some('#') => (head, 0.0, clean.trim_start_matches('#').trim().to_string()),
            Some('-' | '*') => {
                let text = clean.trim_start_matches('-').trim();
                (body, 14.0, format!("• {text}"))
            }
            _ => (body, 0.0, clean),
        };
        for (i, line) in p.wrap(st, &text, w - dx).into_iter().enumerate() {
            let cont = if i > 0 && dx > 0.0 { 11.0 } else { 0.0 };
            lines.push((st, dx + cont, line));
        }
    }
    let more = lines.len() > ROOM;
    lines.truncate(if more { ROOM - 1 } else { ROOM });
    if more {
        lines.push((body, 0.0, "…".to_string()));
    }
    for (i, (st, dx, line)) in lines.iter().enumerate() {
        p.text(x + dx, 118.0 + i as f32 * LINE, *st, line);
    }

    let y = 526.0;
    let back = p.soft((x, y, 150.0, 44.0), tr!("Back", "Voltar"), "B", !busy);
    let done = status.contains(tr!("downloaded", "baixado"));
    let main = (x + w - 210.0, y, 210.0, 44.0);
    let btn = if busy {
        p.soft(main, tr!("Downloading...", "Baixando..."), "", false)
    } else if done {
        p.soft(main, tr!("Done", "Pronto"), "", false)
    } else {
        p.accent(main, tr!("Update", "Atualizar"), "A")
    };
    let st = Ui::new(13.0, if done { DONE } else { kit::LABEL });
    let shown = p.ellipsize(st, status, 306.0);
    p.mid(x + 170.0, y + if busy { 14.0 } else { 22.0 }, st, &shown);
    if busy {
        let at = pct.unwrap_or(0) as f32 / 100.0;
        p.rr((x + 170.0, y + 30.0, 306.0, 5.0), 2.5, kit::hex(0x3a3631));
        p.rr(
            (x + 170.0, y + 30.0, 306.0 * at.max(0.02), 5.0),
            2.5,
            kit::BLUE,
        );
    }
    (btn, back)
}

/// Whether the setup screen should come up — any of the three (plan
/// revision: "liberar continuar somente com a bios": core, DAT e BIOS).
fn core_missing_at_start(core_installed: bool, dat_installed: bool, bios_installed: bool) -> bool {
    !core_installed || !dat_installed || !bios_installed
}

/// O que a tela de primeira abertura mostra: de cada download, o andamento,
/// se terminou e se está baixando.
struct SetupView<'a> {
    core: (&'a str, bool, bool),
    dat: (&'a str, bool, bool),
    bios: (&'a str, bool),
    /// O botão em destaque para quem usa o controle.
    focus: Option<SetupButton>,
}

/// A tela de primeira abertura, dentro da TV: o que falta para jogar, cada
/// item com o botão que resolve e, no lugar dele, "instalado" quando
/// termina.
fn draw_setup(d: &mut Screen, v: &SetupView) {
    let mut p = d.pen(kit::GLASS_W);
    let p = &mut p;
    p.caption(133.0, 78.0, tr!("First time here", "Primeira vez por aqui"));
    let title = Ui::new(30.0, kit::INK).bold();
    p.text(
        133.0,
        96.0,
        title,
        tr!("Welcome to PolystnX", "Bem-vindo ao PolystnX"),
    );
    let st = Ui::new(15.0, kit::LABEL);
    p.text(
        133.0,
        141.0,
        st,
        tr!(
            "To play you need two downloads and the console BIOS.",
            "Para jogar faltam dois downloads e a BIOS do console."
        ),
    );

    let (core, dat) = (v.core, v.dat);
    let rows = [
        (
            SetupButton::Core,
            tr!("PCSX Rearmed core", "Núcleo PCSX Rearmed"),
            tr!("runs the games", "roda os jogos"),
            core.0,
            core.1,
            if core.2 {
                tr!("Downloading...", "Baixando...")
            } else {
                tr!("Download", "Baixar")
            },
            core.2,
        ),
        (
            SetupButton::Dat,
            tr!("No-Intro game list", "Lista de jogos No-Intro"),
            tr!(
                "optional: proper name, year and publisher",
                "opcional: nome certo, ano e editora"
            ),
            dat.0,
            dat.1,
            if dat.2 {
                tr!("Downloading...", "Baixando...")
            } else {
                tr!("Download", "Baixar")
            },
            dat.2,
        ),
        (
            SetupButton::Bios,
            tr!("Console BIOS", "BIOS do console"),
            tr!(
                "put SCPH*.BIN in the bios/ folder",
                "coloque o SCPH*.BIN na pasta bios/"
            ),
            v.bios.0,
            v.bios.1,
            tr!("Look again", "Procurar de novo"),
            false,
        ),
    ];
    for (id, name, what, status, done, action, busy) in rows {
        let b = setup_box(id);
        if v.focus == Some(id) {
            p.border(b, 12.0, 2.0, kit::BLUE, kit::hex(0x202733));
        } else {
            p.border(b, 12.0, 1.0, kit::TILE_EDGE, kit::TILE);
        }
        let mid = b.1 + b.3 / 2.0;
        p.disc(
            b.0 + 26.0,
            mid,
            5.0,
            if done { DONE } else { kit::hex(0x57514a) },
        );
        p.mid(
            b.0 + 48.0,
            mid - 11.0,
            Ui::new(16.0, kit::TEXT).semi(),
            name,
        );
        // O andamento toma o lugar da explicação enquanto há algo a dizer.
        let line = if done || status.is_empty() || id == SetupButton::Bios {
            what
        } else {
            status
        };
        let st = Ui::new(13.0, kit::LABEL);
        let line = p.ellipsize(st, line, 330.0);
        p.mid(b.0 + 48.0, mid + 12.0, st, &line);
        if done {
            let st = Ui::new(14.0, DONE).semi();
            p.right(b.0 + b.2 - 22.0, mid, st, tr!("installed", "instalado"));
        } else {
            let bw = 158.0;
            p.soft(
                (b.0 + b.2 - bw - 15.0, mid - 19.0, bw, 38.0),
                action,
                "",
                !busy,
            );
        }
    }

    let b = setup_box(SetupButton::Continue);
    if v.bios.1 {
        p.accent(b, tr!("Continue", "Continuar"), "START");
    } else {
        p.soft(b, tr!("Continue", "Continuar"), "", false);
        let st = Ui::new(13.0, kit::LABEL);
        p.center(
            kit::GLASS_W / 2.0,
            b.1 + 70.0,
            st,
            tr!(
                "unlocks once the BIOS is found",
                "libera quando a BIOS for encontrada"
            ),
        );
    }
    if v.focus == Some(SetupButton::Continue) {
        let r = (b.0 - 5.0, b.1 - 5.0, b.2 + 10.0, b.3 + 10.0);
        let corners = vec![
            (r.0, r.1),
            (r.0 + r.2, r.1),
            (r.0 + r.2, r.1 + r.3),
            (r.0, r.1 + r.3),
            (r.0, r.1),
        ];
        p.stroke(&[corners], 2.0, kit::BLUE_TEXT);
    }
}

/// Headless preview of the idle screen (dev/testing) — same setup as `run`,
/// one frame captured through the tube instead of a live loop. Shows the
/// first-run setup screen when either download is missing, the plain idle
/// panel otherwise.
pub fn capture_preview(
    cab: &mut Cabinet,
    static_level: f32,
    core_installed: bool,
    dat_installed: bool,
    bios_installed: bool,
    path: &Path,
) -> Result<()> {
    cab.clear_panel();
    if core_missing_at_start(core_installed, dat_installed, bios_installed) {
        let view = SetupView {
            core: ("", core_installed, false),
            dat: ("", dat_installed, false),
            bios: ("", bios_installed),
            focus: None,
        };
        let render = |d: &mut Screen| draw_setup(d, &view);
        cab.capture_idle_2d(SETUP_BG, render, path)
            .map_err(|e| anyhow::anyhow!(e.to_string()))
    } else {
        crate::console_art::load_brand_images(cab);
        cab.capture_static_bmp(static_level, path)
            .map_err(|e| anyhow::anyhow!(e.to_string()))
    }
}

/// O manual do console aberto na TV, na página `page` (dev/testing).
pub fn capture_manual_preview(cab: &mut Cabinet, page: usize, path: &Path) -> Result<()> {
    let mut man = ConsoleManual::open().ok_or_else(|| anyhow::anyhow!("manual não abriu"))?;
    man.page = page;
    let id = crate::shelf::manual_page_id(man.key, page);
    let limit = Instant::now() + Duration::from_secs(30);
    while !cab.has_image(id) && !man.failed && Instant::now() < limit {
        man.poll(cab);
        std::thread::sleep(Duration::from_millis(20));
    }
    let ready = cab.has_image(id);
    let render = |d: &mut Screen| {
        crate::shelf::draw_manual_view(d, man.key, page, man.pages, ready, man.failed);
    };
    cab.capture_idle_2d(SETUP_BG, render, path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

/// A tela de atualização numa foto, sem rede (dev/testing).
pub fn capture_update_preview(
    cab: &mut Cabinet,
    tag: &str,
    changelog: &str,
    path: &Path,
) -> Result<()> {
    cab.clear_panel();
    let render = |d: &mut Screen| {
        draw_update_view(d, tag, changelog, "", false, None);
    };
    cab.capture_idle_2d(SETUP_BG, render, path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

#[cfg(test)]
mod focus_tests {
    use super::*;

    #[test]
    fn items_end_with_the_tv_buttons_in_chin_order() {
        let items = idle_items(&[PanelButton::Insert, PanelButton::Settings], true, true);
        assert_eq!(items[0], IdleFocus::Panel(PanelButton::Insert));
        assert_eq!(items[2], IdleFocus::Arrow(UpdateArrow::App));
        assert_eq!(items[3], IdleFocus::Arrow(UpdateArrow::Core));
        assert_eq!(
            &items[4..],
            &TV_FOCUS.map(IdleFocus::Tv),
            "VOL-, VOL+, MENU, POWER"
        );
    }

    #[test]
    fn focus_defaults_to_the_shelf_button_and_wraps_around() {
        let items = idle_items(&[PanelButton::Settings, PanelButton::Insert], false, false);
        assert_eq!(
            resolve_focus(&items, None),
            IdleFocus::Panel(PanelButton::Insert)
        );
        let last = *items.last().unwrap();
        assert_eq!(step_focus(&items, last, true), items[0], "volta no fim");
        assert_eq!(step_focus(&items, items[0], false), last, "e no começo");
        // Um foco que sumiu da lista cai no padrão.
        let gone = IdleFocus::Arrow(UpdateArrow::App);
        assert_eq!(
            resolve_focus(&items, Some(gone)),
            IdleFocus::Panel(PanelButton::Insert)
        );
    }
}
