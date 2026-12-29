//! The settings screen — the idle screen's/shelf's "Configurações" button,
//! redrawn on the shelf's own layout (plan revision: "a tela de
//! configurações não está no padrão do resto do app — faça a tv na mesma
//! proporção e coloque o painel"): rows inside the tube, exactly like the
//! shelf's grid area, and a flat side panel carrying the section buttons
//! ("jogo", "vídeo", "sistema", "controles") plus "Voltar". No nesting
//! deeper than a section: click a row to act on it (or gamepad nav +
//! Confirm/Back — plan revision: no keyboard shortcuts). Edits save to
//! `polystnx.cfg` immediately, not on some later "apply" step — there's
//! nothing to lose by backing out.

use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use anyhow::Result;
use polystnx_platform::tr::Lang;
use polystnx_platform::Rect;
use polystnx_platform::{
    kit, tr, Cabinet, MenuMode, MenuNav, Platform, Screen, SettingsButton, SettingsPanelInfo, Ui,
    WindowButton,
};

use crate::config::{Config, ShelfTheme};
use crate::controls_screen::{self, ControlsScreen};
use crate::core_update::{self, CoreUpdateMsg};
use crate::rom_rename::{self, RenameOutcome};

const BG: kit::Rgb = kit::hex(0x15120f);

/// A lista nas medidas do vidro (846 de largura): a caixa das linhas, o
/// passo de uma para a outra e quantas cabem — a mesma conta para desenhar
/// e para o clique.
pub(crate) const LIST: (f32, f32, f32) = (65.0, 105.0, 716.0);
pub(crate) const ROW_H: f32 = 52.0;
pub(crate) const ROW_STEP: f32 = 56.0;
pub(crate) const VISIBLE: usize = 8;
/// O trilho dos ajustes graduais: começo e largura.
const SLIDER: (f32, f32) = (503.0, 190.0);

/// The settings sections, in panel order — the tube shows one section's
/// rows at a time; the panel's `Section(i)` buttons switch between them
/// (plan revision: "se for interessante faça secoes na configuração").
fn section_names() -> [&'static str; 6] {
    [
        tr!("controls", "controles"),
        tr!("game", "jogo"),
        tr!("picture & sound", "imagem e som"),
        tr!("shelf", "estante"),
        tr!("system", "sistema"),
        "BIOS",
    ]
}
const SECTIONS: usize = 6;
const SEC_CONTROLES: usize = 0;
const SEC_JOGO: usize = 1;
const SEC_IMAGEM: usize = 2;
const SEC_ESTANTE: usize = 3;
const SEC_SISTEMA: usize = 4;
const SEC_BIOS: usize = 5;

/// LB/RB: a seção vizinha, com volta nas pontas — todas as seções ficam a
/// um aperto de ombro, sem precisar do mouse no painel.
fn step_section(sec: usize, forward: bool) -> usize {
    (sec + if forward { 1 } else { SECTIONS - 1 }) % SECTIONS
}

/// How many rows a section shows — shared by the nav clamps and the click
/// hit-test so they can't drift apart. `controles` tem a própria tela.
fn row_count(sec: usize) -> usize {
    match sec {
        // Cheater Fish / vídeo composto
        SEC_JOGO => 2,
        // tela cheia / som do jogo / volume da TV / brilho / contraste / cor / nitidez /
        // por onde sai o som / flyback / burn-in
        SEC_IMAGEM => 10,
        // tema / sugestão da noite / renomear ROMs
        SEC_ESTANTE => 3,
        // núcleo / checar updates / idioma
        SEC_SISTEMA => 3,
        SEC_CONTROLES => controls_screen::ROWS,
        // uma linha por arquivo de BIOS na pasta
        SEC_BIOS => crate::bios::list(&crate::dirs::bios_dir()).len().max(1),
        _ => 0,
    }
}

/// A linha sob um ponto do vidro (medidas do desenho), com a lista rolada
/// até `top`.
pub(crate) fn list_row_at(x: f32, y: f32, top: usize, count: usize) -> Option<usize> {
    if y < LIST.1 || x < LIST.0 || x > LIST.0 + LIST.2 {
        return None;
    }
    let i = ((y - LIST.1) / ROW_STEP) as usize;
    (i < VISIBLE && top + i < count).then_some(top + i)
}

/// A primeira linha visível, com a escolhida sempre à vista.
pub(crate) fn scroll_to(top: usize, sel: usize, count: usize) -> usize {
    top.clamp((sel + 1).saturating_sub(VISIBLE), sel)
        .min(count.saturating_sub(VISIBLE))
}

/// O cabeçalho das telas de lista: a tela em letra miúda e o título.
pub(crate) fn draw_title(p: &mut kit::Pen, screen: &str, title: &str) {
    let st = Ui::new(12.0, kit::CAPTION).semi().track(0.16);
    p.text(LIST.0, 34.0, st, screen);
    p.text(LIST.0, 52.5, Ui::new(28.0, kit::INK).bold(), title);
}

/// O fundo da linha escolhida, com a barrinha à esquerda acompanhando a
/// curva do canto.
pub(crate) fn draw_lit_row(p: &mut kit::Pen, y: f32) {
    let (x, _, w) = LIST;
    p.rra((x, y, w, ROW_H), 8.0, kit::BLUE, 46);
    for (dx, cut) in [(0.0, 5.2), (1.0, 3.3), (2.0, 2.2)] {
        p.rr((x + dx, y + cut, 1.0, ROW_H - 2.0 * cut), 0.0, kit::BLUE);
    }
}

/// A barra fina à direita da lista, quando ela não cabe inteira.
pub(crate) fn draw_list_scroll(p: &mut kit::Pen, top: usize, count: usize) {
    if count <= VISIBLE {
        return;
    }
    let (x, y, w) = LIST;
    let h = VISIBLE as f32 * ROW_STEP - (ROW_STEP - ROW_H);
    let part = h * VISIBLE as f32 / count as f32;
    let at = (h - part) * top as f32 / (count - VISIBLE) as f32;
    p.rr((x + w + 5.0, y, 4.0, h), 2.0, kit::hex(0x26231f));
    p.rr((x + w + 5.0, y + at, 4.0, part), 2.0, kit::hex(0x6b655c));
}

/// Where the "Núcleo" row's background download stands right now — drives
/// both its label and whether `Confirm` on it starts a new one.
enum CoreStatus {
    Idle,
    Downloading { downloaded: u64, total: Option<u64> },
    Done,
    Failed(String),
}

/// Run the settings screen until the player backs all the way out. Returns
/// `true` if the whole app should quit (window closed / Cmd-Q) instead of
/// returning to the shelf.
pub fn run(plat: &mut Platform, cab: &mut Cabinet, cfg: &mut Config) -> Result<bool> {
    let mut sec = SEC_CONTROLES;
    let mut sel: usize = 0;
    let mut top: usize = 0;
    // Onde o "voltar" do pé foi desenhado: também se clica.
    let mut hints: Option<Rect> = None;
    let mut controls = ControlsScreen::new();
    let mut core_status = CoreStatus::Idle;
    let mut core_worker: Option<Receiver<CoreUpdateMsg>> = None;
    // The last "Renomear ROMs" result, shown as that row's own label until
    // the next click (plan revision) — synchronous (plain disk renames, no
    // network), so unlike the core download there's no worker/progress to
    // track, just a one-shot summary.
    let mut rename_status: Option<String> = None;
    let frame_time = crate::runner::UI_FRAME;
    let mut next = Instant::now();

    loop {
        // O volume e a imagem também mudam pelos botões do queixo enquanto
        // as configurações estão abertas: as linhas leem o que a TV mostra.
        cfg.tv_volume = cab.volume();
        let pic = cab.picture();
        cfg.tv_picture = [pic.brilho, pic.contraste, pic.cor, pic.nitidez];
        if let Some(rx) = &core_worker {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    CoreUpdateMsg::Progress { downloaded, total } => {
                        core_status = CoreStatus::Downloading { downloaded, total };
                    }
                    CoreUpdateMsg::Done => {
                        core_status = CoreStatus::Done;
                        core_worker = None;
                        break;
                    }
                    CoreUpdateMsg::Failed(e) => {
                        core_status = CoreStatus::Failed(e);
                        core_worker = None;
                        break;
                    }
                }
            }
        }

        let capturing = sec == SEC_CONTROLES && controls.capturing();
        let poll_mode = if capturing {
            MenuMode::CaptureKey
        } else {
            MenuMode::Nav
        };
        let m = plat.poll_menu(poll_mode);
        if m.quit {
            return Ok(true);
        }

        if capturing {
            controls.on_capture(plat, cfg, &m);
        } else {
            // Mouse click — the panel's section buttons (and "Voltar") come
            // first, then the rows inside the tube. Every action here also
            // has a gamepad-nav path below (`m.nav`), this just adds the
            // click-driven one (plan revision: no keyboard shortcuts).
            if let Some((cx, cy)) = m.click {
                let (ox, oy) = cab.window_to_output(cx, cy);
                cab.try_tv_click(ox, oy);
                if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                    return Ok(true);
                }
                match cab.hit_settings_button(ox, oy) {
                    Some(SettingsButton::Back) => return Ok(false),
                    Some(SettingsButton::Section(i)) => {
                        controls.cancel();
                        sec = i.min(SECTIONS - 1);
                        sel = 0;
                        top = 0;
                    }
                    None => {
                        if let Some((lx, ly)) = cab.hit_screen_point(ox, oy) {
                            let k = kit::GLASS_W / cab.glass_size().0.max(1) as f32;
                            let (lx, ly) = (lx as f32 * k, ly as f32 * k);
                            if hints.is_some_and(|r| {
                                r.contains_point(((lx / k) as i32, (ly / k) as i32))
                            }) {
                                return Ok(false);
                            }
                            if sec == SEC_CONTROLES {
                                if let Some(i) = controls.row_at((lx, ly)) {
                                    controls.sel = i;
                                    controls.activate(plat, cfg);
                                }
                            } else if let Some(i) = list_row_at(lx, ly, top, row_count(sec)) {
                                sel = i;
                                // No trilho, o clique põe o valor direto.
                                let at = (lx - SLIDER.0) / SLIDER.1;
                                if sec == SEC_IMAGEM
                                    && (2..=6).contains(&i)
                                    && (-0.06..=1.06).contains(&at)
                                {
                                    set_tv_row(cfg, cab, i, at);
                                    continue;
                                }
                                activate_row(
                                    cab,
                                    cfg,
                                    sec,
                                    i,
                                    &mut core_status,
                                    &mut core_worker,
                                    &mut rename_status,
                                );
                            }
                        }
                    }
                }
            }
            for nav in &m.nav {
                if sec == SEC_CONTROLES {
                    match nav {
                        MenuNav::Up => controls.sel = controls.sel.saturating_sub(1),
                        MenuNav::Down => {
                            controls.sel = (controls.sel + 1).min(controls_screen::ROWS - 1)
                        }
                        MenuNav::Left | MenuNav::Right => {
                            controls.adjust(matches!(nav, MenuNav::Right))
                        }
                        MenuNav::Confirm => controls.activate(plat, cfg),
                        _ => {}
                    }
                    if controls.capturing() {
                        // O resto deste quadro já é captura.
                        break;
                    }
                }
                match nav {
                    MenuNav::Up => sel = sel.saturating_sub(1),
                    MenuNav::Down => {
                        sel = (sel + 1).min(row_count(sec).saturating_sub(1));
                    }
                    MenuNav::Back => return Ok(false),
                    // LB/RB trocam de seção.
                    MenuNav::PageUp | MenuNav::PageDown => {
                        sec = step_section(sec, matches!(nav, MenuNav::PageDown));
                        controls.cancel();
                        sel = 0;
                        top = 0;
                    }
                    MenuNav::Confirm => {
                        activate_row(
                            cab,
                            cfg,
                            sec,
                            sel,
                            &mut core_status,
                            &mut core_worker,
                            &mut rename_status,
                        );
                    }
                    // The toggle/slider rows keep their old left/right
                    // feel; everything else ignores them.
                    MenuNav::Left => adjust_row(cfg, sec, sel, cab, false),
                    MenuNav::Right => adjust_row(cfg, sec, sel, cab, true),
                    _ => {}
                }
            }
            top = scroll_to(top, sel, row_count(sec));
        }

        // The flat side panel — section buttons + Voltar, rebuilt every
        // frame like the shelf's own panel.
        cab.set_settings_panel(SettingsPanelInfo {
            title: tr!("settings", "configurações").to_string(),
            sections: section_names().map(str::to_string).to_vec(),
            selected: sec,
        });

        let view = SectionView {
            sel: Some(sel),
            top,
            controls: (&controls, &*plat),
            core: &core_status,
            rename: rename_status.as_deref(),
        };
        let render = |d: &mut Screen| hints = draw_section(d, cfg, sec, &view);
        cab.frame_settings(BG, render);

        crate::runner::pace_ui(&mut next, frame_time, plat, cab);
    }
}

/// Act on row `i` of the current section — the click path and the gamepad's
/// Confirm both land here, so they can't drift apart.
fn activate_row(
    cab: &mut Cabinet,
    cfg: &mut Config,
    sec: usize,
    i: usize,
    core_status: &mut CoreStatus,
    core_worker: &mut Option<Receiver<CoreUpdateMsg>>,
    rename_status: &mut Option<String>,
) {
    match sec {
        SEC_ESTANTE if i == 2 => *rename_status = Some(run_rom_rename()),
        SEC_SISTEMA if i == 0 => start_core_download(core_status, core_worker),
        // Volume e imagem da TV: o clique avança um passo e volta ao começo
        // depois do máximo (o ←/→ do controle anda nos dois sentidos).
        SEC_IMAGEM if (2..=6).contains(&i) => step_tv_row(cfg, cab, i, 1, true),
        SEC_BIOS => {
            let files = crate::bios::list(&crate::dirs::bios_dir());
            if let Some(info) = files.get(i) {
                let same = cfg.bios_default.as_deref() == Some(info.file.as_str());
                cfg.bios_default = if same { None } else { Some(info.file.clone()) };
                let _ = cfg.save();
                crate::bios::selected_system_dir(
                    &crate::dirs::bios_dir(),
                    cfg.bios_default.as_deref(),
                );
            }
        }
        _ => adjust_row(cfg, sec, i, cab, true),
    }
}

/// Esquerda/direita na linha `sel`; as que não têm o que ajustar ignoram.
fn adjust_row(cfg: &mut Config, sec: usize, sel: usize, cab: &mut Cabinet, right: bool) {
    let flip = |v: &mut bool| *v = !*v;
    match (sec, sel) {
        (SEC_JOGO, 0) => flip(&mut cfg.cheater_fish),
        (SEC_JOGO, 1) => flip(&mut cfg.av_composto),
        (SEC_IMAGEM, 0) => {
            flip(&mut cfg.fullscreen);
            cab.toggle_fullscreen();
        }
        (SEC_IMAGEM, 1) => flip(&mut cfg.mute_game),
        (SEC_IMAGEM, 2..=6) => {
            return step_tv_row(cfg, cab, sel, if right { 1 } else { -1 }, false)
        }
        (SEC_IMAGEM, 7) => flip(&mut cfg.tv_speaker),
        (SEC_IMAGEM, 8) => flip(&mut cfg.flyback_whine),
        (SEC_IMAGEM, 9) => flip(&mut cfg.burn_in),
        (SEC_ESTANTE, 0) => {
            // Cinco temas em círculo: quatro para a frente é um para trás.
            for _ in 0..if right { 1 } else { 4 } {
                cfg.shelf_theme = cfg.shelf_theme.cycle();
            }
        }
        (SEC_ESTANTE, 1) => flip(&mut cfg.night_pick),
        (SEC_SISTEMA, 1) => flip(&mut cfg.check_updates_on_start),
        (SEC_SISTEMA, 2) => {
            cfg.lang = cfg.lang.other();
            polystnx_platform::tr::set_lang(cfg.lang);
        }
        _ => return,
    }
    crate::apply_tv_settings(cfg, cab);
    let _ = cfg.save();
}

/// As linhas de volume e de imagem da TV (linhas 2..=6 de "imagem e som"):
/// anda um passo (`dir` = ±1; o volume de 1 em 1, a imagem de 5 em 5) e
/// aplica na hora no gabinete. Com `wrap`, passar do máximo volta ao zero
/// (o clique); sem ele, para nos limites (as setas).
fn step_tv_row(cfg: &mut Config, cab: &mut Cabinet, row: usize, dir: i32, wrap: bool) {
    if row == 2 {
        let v = cfg.tv_volume as i32 + dir;
        let v = if wrap && v > 16 { 0 } else { v.clamp(0, 16) };
        cfg.tv_volume = v as u8;
    } else {
        let k = row - 3;
        let v = cfg.tv_picture[k] as i32 + dir * 5;
        let v = if wrap && v > 100 { 0 } else { v.clamp(0, 100) };
        cfg.tv_picture[k] = v as u8;
    }
    crate::apply_tv_settings(cfg, cab);
    let _ = cfg.save();
}

/// O clique no trilho de um desses ajustes: `at` vai de 0 a 1.
fn set_tv_row(cfg: &mut Config, cab: &mut Cabinet, row: usize, at: f32) {
    let at = at.clamp(0.0, 1.0);
    if row == 2 {
        cfg.tv_volume = (at * 16.0).round() as u8;
    } else {
        cfg.tv_picture[row - 3] = ((at * 20.0).round() * 5.0) as u8;
    }
    step_tv_row(cfg, cab, row, 0, false);
}

/// Kick off a background download of the PCSX Rearmed core (plan: "opção pra
/// baixar o PCSX Rearmed... e opção de update do núcleo" — one action serves both,
/// the buildbot only ever serves "latest"). No-op while one is already in
/// flight. The standard background-thread + `mpsc` shape of this app —
/// `settings::run`'s loop drains it with `try_recv()` every frame.
fn start_core_download(status: &mut CoreStatus, worker: &mut Option<Receiver<CoreUpdateMsg>>) {
    if matches!(status, CoreStatus::Downloading { .. }) {
        return;
    }
    let Some(url) = core_update::core_download_url() else {
        *status = CoreStatus::Failed(
            tr!(
                "no automatic build for this platform",
                "sem build automática pra esta plataforma"
            )
            .to_string(),
        );
        return;
    };
    let (tx, rx) = mpsc::channel();
    let dest = crate::dirs::core_dir();
    std::thread::spawn(move || core_update::download_and_install(&url, &dest, &tx));
    *worker = Some(rx);
    *status = CoreStatus::Downloading {
        downloaded: 0,
        total: None,
    };
}

/// How long since the installed core was written, in the coarse terms
/// `draw_sistema`'s row wants — `None` if there's no core installed at all.
fn core_installed_label() -> Option<String> {
    let path = crate::dirs::core_dir().join(core_update::core_file_name());
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    let days = modified.elapsed().unwrap_or_default().as_secs() / 86_400;
    Some(match days {
        0 => tr!("installed today", "instalado hoje").to_string(),
        1 => tr!("installed 1 day ago", "instalado há 1 dia").to_string(),
        n => tr!(
            format!("installed {n} days ago"),
            format!("instalado há {n} dias")
        ),
    })
}

/// Run the rename synchronously (plain disk renames — fast enough even for
/// a few hundred ROMs that there's no need for `start_core_download`'s
/// background-thread treatment) and turn the result into the row's next
/// label (plan: "renomear automaticamente no padrao no-intro").
fn run_rom_rename() -> String {
    let outcome = rom_rename::rename_to_nointro(
        &crate::dirs::roms_dir(),
        &crate::dirs::nointro_dat_path(),
        &crate::dirs::saves_dir(),
        &crate::dirs::notes_dir(),
        &crate::dirs::assets_dir(),
    );
    match outcome {
        RenameOutcome::Renamed(list) => {
            for r in &list {
                log::info!("rom rename: {} -> {}", r.old, r.new);
            }
            match list.len() {
                1 => tr!("1 renamed", "1 renomeada").to_string(),
                n => tr!(format!("{n} renamed"), format!("{n} renomeadas")),
            }
        }
        RenameOutcome::NothingToDo => tr!("none needed it", "nenhuma precisava").to_string(),
    }
}

/// O que a linha do núcleo mostra à direita.
fn core_row_value(status: &CoreStatus) -> String {
    match status {
        CoreStatus::Downloading { downloaded, total } => {
            let mb = |b: u64| b as f64 / 1_048_576.0;
            let what = tr!("downloading", "baixando");
            match total {
                Some(t) => format!("{what}... {:.1}/{:.1} MB", mb(*downloaded), mb(*t)),
                None => format!("{what}... {:.1} MB", mb(*downloaded)),
            }
        }
        CoreStatus::Done => tr!("up to date", "atualizado").to_string(),
        CoreStatus::Failed(e) => tr!(format!("failed: {e}"), format!("falhou: {e}")),
        CoreStatus::Idle => core_installed_label()
            .unwrap_or_else(|| tr!("not installed", "não instalado").to_string()),
    }
}

/// O que fica à direita do nome da linha.
enum Ctl {
    Toggle(bool),
    /// Posição (0 a 1) e o valor por extenso.
    Slider(f32, String),
    /// Um valor ou o resultado da última vez, só texto.
    Value(String),
    /// Uma escolha entre várias: "‹ x ›".
    Pick(&'static str),
}

/// O nome do móvel da estante na linha "Tema".
fn theme_name(theme: ShelfTheme) -> &'static str {
    match theme {
        ShelfTheme::Wood => tr!("wooden bookcase", "móvel de madeira"),
        ShelfTheme::Metal => tr!("metal rental-store rack", "expositor de metal da locadora"),
        ShelfTheme::HiFi => tr!("black stereo rack", "rack de som preto"),
        ShelfTheme::Memphis => tr!("90s bedroom", "quarto anos 90"),
        ShelfTheme::Arcade => tr!("arcade", "fliperama"),
        ShelfTheme::Ps1 => tr!("PS1 console", "console PS1"),
    }
}

/// O que o desenho de uma seção precisa além da configuração.
struct SectionView<'a> {
    /// A linha acesa (`None` nas fotos).
    sel: Option<usize>,
    top: usize,
    controls: (&'a ControlsScreen, &'a Platform),
    core: &'a CoreStatus,
    rename: Option<&'a str>,
}

/// As linhas de uma seção, na mesma ordem de `activate_row`.
fn section_rows(sec: usize, cfg: &Config, view: &SectionView) -> Vec<(String, Ctl)> {
    let row = |label: &str, ctl| (label.to_string(), ctl);
    match sec {
        SEC_JOGO => vec![
            row(
                tr!(
                    "Cheater Fish (cheats before the game)",
                    "Cheater Fish (cheats antes do jogo)"
                ),
                Ctl::Toggle(cfg.cheater_fish),
            ),
            row(
                tr!("Composite video (AV cable)", "Vídeo composto (cabo AV)"),
                Ctl::Toggle(cfg.av_composto),
            ),
        ],
        SEC_IMAGEM => {
            let pic = |label: &str, k: usize| {
                let v = cfg.tv_picture[k];
                row(label, Ctl::Slider(v as f32 / 100.0, v.to_string()))
            };
            let sound = if cfg.tv_speaker {
                tr!("TV speaker (mono)", "alto-falante da TV (mono)")
            } else {
                tr!("3-in-1 stereo", "3 em 1 estéreo")
            };
            vec![
                row(tr!("Fullscreen", "Tela cheia"), Ctl::Toggle(cfg.fullscreen)),
                row(
                    tr!(
                        "Mute the game (drive only)",
                        "Silenciar o jogo (só o leitor)"
                    ),
                    Ctl::Toggle(cfg.mute_game),
                ),
                row(
                    tr!("TV volume", "Volume da TV"),
                    Ctl::Slider(
                        cfg.tv_volume as f32 / 16.0,
                        format!("{} / 16", cfg.tv_volume),
                    ),
                ),
                pic(tr!("Brightness", "Brilho"), 0),
                pic(tr!("Contrast", "Contraste"), 1),
                pic(tr!("Color", "Cor"), 2),
                pic(tr!("Sharpness", "Nitidez"), 3),
                row(tr!("Game sound", "Som do jogo"), Ctl::Pick(sound)),
                row(
                    tr!("Flyback whine (~15 kHz)", "Chiado do flyback (~15 kHz)"),
                    Ctl::Toggle(cfg.flyback_whine),
                ),
                row(
                    tr!("Tube burn-in", "Burn-in do tubo"),
                    Ctl::Toggle(cfg.burn_in),
                ),
            ]
        }
        SEC_ESTANTE => vec![
            row(tr!("Theme", "Tema"), Ctl::Pick(theme_name(cfg.shelf_theme))),
            row(
                tr!("Tonight's pick", "Sugestão da noite"),
                Ctl::Toggle(cfg.night_pick),
            ),
            row(
                tr!(
                    "Rename ROMs to No-Intro names",
                    "Renomear ROMs para o padrão No-Intro"
                ),
                Ctl::Value(view.rename.unwrap_or("").to_string()),
            ),
        ],
        SEC_SISTEMA => vec![
            row(
                tr!(
                    "Update the PCSX Rearmed core",
                    "Atualizar o núcleo PCSX Rearmed"
                ),
                Ctl::Value(core_row_value(view.core)),
            ),
            row(
                tr!(
                    "Check for updates on launch",
                    "Verificar atualizações ao abrir"
                ),
                Ctl::Toggle(cfg.check_updates_on_start),
            ),
            row(tr!("Language", "Idioma"), Ctl::Pick(lang_name(cfg.lang))),
        ],
        SEC_CONTROLES => Vec::new(),
        _ => {
            let files = crate::bios::list(&crate::dirs::bios_dir());
            if files.is_empty() {
                return vec![row(
                    tr!("No BIOS installed", "Nenhuma BIOS instalada"),
                    Ctl::Value(
                        tr!(
                            "put the .BIN file in bios/",
                            "coloque o arquivo .BIN em bios/"
                        )
                        .to_string(),
                    ),
                )];
            }
            files
                .iter()
                .map(|b| {
                    let on = cfg.bios_default.as_deref() == Some(b.file.as_str());
                    (b.label(), Ctl::Toggle(on))
                })
                .collect()
        }
    }
}

/// O nome da língua na linha "Idioma".
fn lang_name(lang: Lang) -> &'static str {
    match lang {
        Lang::En => tr!("English", "Inglês"),
        Lang::Pt => "Português (Brasil)",
    }
}

/// Uma seção inteira dentro do vidro. Devolve onde ficou o "voltar" do pé.
fn draw_section(d: &mut Screen, cfg: &Config, sec: usize, view: &SectionView) -> Option<Rect> {
    let mut p = d.pen(kit::GLASS_W);
    let p = &mut p;
    let (x, top, w) = LIST;
    draw_title(p, tr!("SETTINGS", "CONFIGURAÇÕES"), section_names()[sec]);
    if sec == SEC_CONTROLES {
        let (controls, plat) = view.controls;
        controls.draw(p, plat, cfg);
    }
    if sec == SEC_BIOS {
        let st = Ui::new(13.0, kit::LABEL);
        let chosen = match &cfg.bios_default {
            Some(_) => tr!(
                "the console starts with the marked BIOS",
                "o console liga com a BIOS marcada"
            ),
            None if crate::bios::any_installed(&crate::dirs::bios_dir()) => {
                tr!(
                    "none marked: the core picks one",
                    "nenhuma marcada: o núcleo escolhe sozinho"
                )
            }
            None => "",
        };
        p.right(x + w - 18.0, 74.0, st, chosen);
    }

    let rows = section_rows(sec, cfg, view);
    let count = rows.len();
    let text = kit::hex(0xe8e3db);
    for (i, (label, ctl)) in rows.iter().enumerate().skip(view.top).take(VISIBLE) {
        let y = top + (i - view.top) as f32 * ROW_STEP;
        let (mid, right) = (y + ROW_H / 2.0, x + w - 18.0);
        if view.sel == Some(i) {
            draw_lit_row(p, y);
        }
        let st = Ui::new(16.0, text);
        let used = match ctl {
            Ctl::Toggle(on) => {
                let (track, knob, kx) = if *on {
                    (kit::hex(0x3f78c9), kit::hex(0xf3f7ff), 28.0)
                } else {
                    (kit::hex(0x3a3631), kit::hex(0x8f897f), 12.0)
                };
                p.rr((right - 40.0, mid - 12.0, 40.0, 24.0), 12.0, track);
                p.disc(right - 40.0 + kx, mid, 10.0, knob);
                40.0
            }
            Ctl::Slider(v, value) => {
                p.right(right, mid, Ui::new(16.0, kit::INK), value);
                let (sx, sw) = SLIDER;
                p.rr((sx, mid - 2.5, sw, 5.0), 2.5, kit::hex(0x3a3631));
                if *v > 0.0 {
                    p.rr((sx, mid - 2.5, sw * v, 5.0), 2.5, kit::BLUE);
                }
                p.disc(sx + sw * v, mid, 8.5, kit::hex(0xe4dfd7));
                right - sx
            }
            Ctl::Value(value) => {
                let st = Ui::new(14.0, kit::hex(0xb8b1a6));
                let value = p.ellipsize(st, value, 380.0);
                p.right(right, mid, st, &value)
            }
            Ctl::Pick(value) => {
                let arrow = Ui::new(16.0, kit::LABEL);
                let mut rx = right;
                rx -= p.right(rx, mid, arrow, "›") + 10.0;
                rx -= p.right(rx, mid, Ui::new(16.0, kit::INK), value) + 10.0;
                rx -= p.right(rx, mid, arrow, "‹");
                right - rx
            }
        };
        let label = p.ellipsize(st, label, w - 36.0 - used - 16.0);
        p.mid(x + 18.0, mid, st, &label);
    }
    draw_list_scroll(p, view.top, count);

    let mut hints: Vec<(&[&str], &str)> = Vec::new();
    if sec == SEC_CONTROLES {
        hints.push((&["✚"], tr!("pick the button", "escolhe o botão")));
    } else {
        hints.push((&["↕"], tr!("row", "linha")));
    }
    // A BIOS só muda com o A.
    if !matches!(sec, SEC_CONTROLES | SEC_BIOS) {
        hints.push((&["↔"], tr!("adjust", "ajusta")));
    }
    hints.push((&["A"], tr!("change", "muda")));
    hints.push((&["LB RB"], tr!("section", "seção")));
    hints.push((&["B"], tr!("back", "volta")));
    let left = (kit::GLASS_W - p.hints_w(&hints)) / 2.0;
    let mid = p.height() - 50.0;
    p.hints(left, mid, &hints).pop()
}

/// Headless preview of one section (dev/testing) — not part of the
/// interactive `run` loop. Accepts the section names, plus the old
/// "main"/"controls" aliases.
pub fn capture_preview(
    plat: &Platform,
    cab: &mut Cabinet,
    cfg: &Config,
    screen: &str,
    path: &std::path::Path,
) -> Result<()> {
    let sec = match screen {
        "imagem" | "video" | "som" => SEC_IMAGEM,
        "estante" => SEC_ESTANTE,
        "sistema" => SEC_SISTEMA,
        "bios" => SEC_BIOS,
        "controls" => SEC_CONTROLES,
        _ => SEC_JOGO,
    };
    cab.set_settings_panel(SettingsPanelInfo {
        title: tr!("settings", "configurações").to_string(),
        sections: section_names().map(str::to_string).to_vec(),
        selected: sec,
    });
    let sel = match screen {
        "som" => 9,
        "imagem" | "video" => 2,
        _ => 0,
    };
    let mut controls = ControlsScreen::new();
    controls.sel = sel;
    let view = SectionView {
        sel: Some(sel),
        top: scroll_to(0, sel, row_count(sec)),
        controls: (&controls, plat),
        core: &CoreStatus::Idle,
        rename: None,
    };
    let render = |d: &mut Screen| {
        draw_section(d, cfg, sec, &view);
    };
    cab.capture_settings(BG, render, path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_land_on_the_row_they_point_at() {
        let row = |i: f32| LIST.1 + ROW_STEP * i + 5.0;
        assert_eq!(list_row_at(100.0, LIST.1 - 1.0, 0, 7), None);
        assert_eq!(list_row_at(100.0, row(0.0), 0, 7), Some(0));
        assert_eq!(list_row_at(100.0, row(2.0), 3, 14), Some(5));
        // Abaixo da última linha e fora da lista: nada.
        assert_eq!(list_row_at(100.0, row(3.0), 0, 3), None);
        assert_eq!(list_row_at(100.0, row(VISIBLE as f32), 0, 14), None);
        assert_eq!(list_row_at(20.0, row(0.0), 0, 7), None);
    }

    #[test]
    fn the_list_scrolls_to_keep_the_choice_in_view() {
        assert_eq!(scroll_to(0, VISIBLE - 1, 14), 0);
        assert_eq!(scroll_to(0, VISIBLE, 14), 1);
        assert_eq!(scroll_to(6, 2, 14), 2);
        assert_eq!(scroll_to(0, 13, 14), 14 - VISIBLE);
        assert_eq!(scroll_to(5, 1, 3), 0);
    }

    #[test]
    fn sections_go_around_both_ways() {
        assert_eq!(section_names().len(), SECTIONS);
        assert_eq!(step_section(SEC_CONTROLES, false), SEC_BIOS);
        for sec in 0..SECTIONS {
            assert_eq!(step_section(step_section(sec, true), false), sec);
        }
    }
}
