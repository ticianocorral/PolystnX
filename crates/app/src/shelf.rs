//! The selector shelf, factored out of the `selector` binary so `polystnx` can
//! show it between games: a scrollable grid of covers (or a multicart-style
//! list when no cover art is around) with a details panel, mouse and gamepad
//! navigation only (plan revision: no keyboard shortcuts, so type-to-search
//! is gone too — except for the shelf's own title filter, the one deliberate
//! exception, same as the pause book's free-text note). Cover/logo art is
//! local — dropped by hand into `assets/cover/`/`assets/logo/` (plan §4.3) —
//! matched by the ROM's file name (peeling variant tags down to the base
//! name) and decoded lazily as tiles scroll into view. The details panel itself is drawn flat by
//! `Cabinet` (plan revision: "o painel nao pode estar dentro da TV") —
//! outside the tube's warp, like the in-game side panel — so this module only
//! ever deals with what is inside `Cabinet::glass_size`; the shelf furniture
//! itself (geometry and drawing) is in `shelf_view`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use polystnx_domain::{Catalog, CatalogEntry, Order};
use polystnx_platform::{
    kit, tr, Cabinet, MenuMode, MenuNav, Osk, OskOutcome, PanelSection, Platform, Rect, Screen,
    ShelfButton, ShelfPanelInfo, TextField, Ui, WindowButton,
};

use crate::config::ShelfTheme;
use crate::idle;
use crate::night_pick;
use crate::settings::{
    draw_list_scroll, draw_lit_row, draw_title, list_row_at, scroll_to, LIST, ROW_H, ROW_STEP,
    VISIBLE,
};
use crate::shelf_nav::{Act, Cursor, Focus, Sizes};
use crate::shelf_view::{self as view, Cover, Layout, Tool, Zone};

/// A faixa de favoritos rola para os lados, mas não cresce sem limite.
const STRIP_CAP: usize = 60;
/// O tamanho máximo do texto da busca.
const FILTER_LIMIT: usize = 40;

const BG: kit::Rgb = kit::hex(0x121215);
/// O fundo das telas de leitura e de lista.
const PAGE_BG: kit::Rgb = kit::hex(0x15120f);
/// A estante assenta opaca sobre a tela da TV; a entrada sobe até aqui.
const SHELF_ALPHA: f32 = 1.0;

/// What the player did on the shelf.
pub enum Pick {
    /// Launch this ROM (already marked played in the catalogue).
    Play {
        rom: PathBuf,
        /// Local logo art (`assets/logo/<rom stem>.*`), if one exists — for
        /// the side panel during play (plan §3.2).
        wheel: Option<PathBuf>,
        /// Local cartridge art (`assets/cartridge/<rom stem>.*`), if one
        /// exists — shown in the panel alongside the logo (plan revision).
        cartridge: Option<PathBuf>,
        /// O nome canônico (No-Intro, do DAT) para o topo do painel — os
        /// arquivos de save/nota continuam chaveados pelo nome do arquivo.
        title: Option<String>,
    },
    /// Clicked "Voltar", or a gamepad's Back button — back out to the
    /// idle/root screen. The app keeps running.
    Back,
    /// Window closed / Cmd-Q — tear the app down.
    Quit,
    /// Clicked "Configurações" — open the settings screen, then come back to
    /// the shelf.
    Settings,
    /// Clicked "Histórico" — open the all-time most-played list (plan
    /// revision), then come back to the shelf.
    History,
    /// "Álbum" — os prints de todos os jogos, e de volta à estante.
    Album,
    /// Clicked "Atualizar" (plan revision: "adicionar opção de atualizar a
    /// estante para buscar jogos novos sem precisar abrir e fechar o app")
    /// — the caller re-scans `roms/` and reopens the shelf with the fresh
    /// catalog.
    Refresh,
}

/// Knobs for [`run`].
pub struct ShelfOpts {
    pub order: Order,
    /// Headless smoke test: stop after N frames and return [`Pick::Quit`].
    pub max_frames: Option<u64>,
    /// Headless: on the last frame, save the shelf (through the tube) here.
    pub shot: Option<PathBuf>,
    /// Ease in from residual signal-off static instead of cutting in cold —
    /// the static level to fade from (plan §3.3). `None` draws from frame one.
    pub fade_in: Option<f32>,
    /// Headless only: pre-apply this as the title filter from frame one,
    /// as if the player had already typed and committed it — there's no way
    /// to simulate real typing in a headless run, so this is how `--shot`
    /// verifies the filtered view (plan revision).
    pub preset_filter: Option<String>,
    /// O móvel da estante.
    pub theme: ShelfTheme,
    /// O botão "sugestão" no alto.
    pub night_pick: bool,
    /// Só para as fotos: o que já aparece aberto.
    pub open: Option<Open>,
}

/// Ver [`ShelfOpts::open`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Open {
    /// O cartão da sugestão, sempre com o mesmo sorteio.
    Night,
    /// A busca, com o teclado na tela.
    Search,
}

impl Default for ShelfOpts {
    fn default() -> Self {
        Self {
            order: Order::Shelf,
            max_frames: None,
            shot: None,
            fade_in: None,
            preset_filter: None,
            theme: ShelfTheme::default(),
            night_pick: false,
            open: None,
        }
    }
}

/// Texture keys for a game's art. No tempo do cartucho eram fatias do SHA1
/// (hex); para disco a chave estável é o **serial**, que não é hex — então a
/// família inteira vira splitmix64 sobre a chave, com um sal por uso
/// (mesma fórmula do `manual_page_id`).
fn art_id(key: &str, salt: u64) -> u64 {
    let mut acc = 0x9E37_79B9_7F4A_7C15u64 ^ salt.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    for b in key.bytes() {
        acc ^= b as u64;
        acc = acc.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        acc ^= acc >> 33;
    }
    acc
}

/// Texture key for a game's cover.
fn cover_id(key: &str) -> u64 {
    art_id(key, 0)
}

/// Texture key for a game's wheel logo.
fn wheel_id(key: &str) -> u64 {
    art_id(key, 1)
}

/// Texture key for a game's disc art (era o cartucho no irmão de SNES; a
/// cena do PSX usa `assets/disc/`, Fase 3 — a estante mantém o slot).
fn cartridge_id(key: &str) -> u64 {
    art_id(key, 2)
}

/// Texture key de uma página do manual em PDF (plan revision: "colocar
/// suporte para abrir manual pdf") — hash do sha1 + página com o bit alto
/// (nunca colide com as chaves de arte do jogo).
pub(crate) fn manual_page_id(sha1: &str, page: usize) -> u64 {
    format!("{sha1}:{page}")
        .bytes()
        .fold(0x9E37_79B9_7F4A_7C15u64, |mut acc, b| {
            acc ^= b as u64;
            acc = acc.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
            acc ^= acc >> 33;
            acc
        })
        | (1 << 62)
}

/// O manual da ROM em `dir` (`assets/manual/<nome da rom>.pdf`, pasta ou imagem),
/// com o mesmo casamento por nome/variantes da arte local.
pub(crate) fn find_local_manual(dir: &Path, rom_path: &str) -> Option<PathBuf> {
    let rom = Path::new(rom_path);
    if !crate::poly::pages(rom, "manual").is_empty() {
        return Some(rom.join("manual"));
    }
    if let Some(inside) = crate::poly::asset(rom, "manual", &MANUAL_EXTS) {
        return Some(inside);
    }
    let stem = Path::new(rom_path).file_stem()?.to_str()?;
    let mut candidates = vec![stem.to_string()];
    let mut cur = stem.to_string();
    while cur.ends_with(')') {
        match cur.rfind(" (") {
            Some(idx) => {
                cur.truncate(idx);
                candidates.push(cur.clone());
            }
            None => break,
        }
    }
    candidates
        .into_iter()
        .find_map(|cand| manual_in(dir, &cand))
}

const MANUAL_EXTS: [&str; 5] = ["pdf", "jpg", "jpeg", "png", "bmp"];

/// O manual chamado `name` em `dir`: `<name>.pdf`, a pasta `<name>/` com as
/// páginas em imagem, ou uma imagem só `<name>.jpg`.
fn manual_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let file = |ext: &str| Some(dir.join(format!("{name}.{ext}"))).filter(|p| p.is_file());
    let folder = || {
        let p = dir.join(name);
        let pages = p.is_dir().then(|| crate::manual::image_pages(&p))??;
        (!pages.is_empty()).then_some(p)
    };
    file("pdf")
        .or_else(folder)
        .or_else(|| MANUAL_EXTS[1..].iter().find_map(|ext| file(ext)))
}

/// Os botões do leitor de manual, no vidro: anterior, próxima e voltar.
pub(crate) type ManualRects = (Rect, Rect, Rect);

/// O leitor de manual na TV: a página inteira e, embaixo, os botões.
/// Devolve onde eles ficaram, para o clique do quadro seguinte.
pub(crate) fn draw_manual_view(
    d: &mut Screen,
    sha1: &str,
    page: usize,
    pages: usize,
    page_ready: bool,
    failed: bool,
) -> ManualRects {
    let mut p = d.pen(kit::GLASS_W);
    let h = p.height();
    let mid = kit::GLASS_W / 2.0;
    let area = (60.0, 34.0, kit::GLASS_W - 120.0, h - 128.0);
    let id = manual_page_id(sha1, page);
    if page_ready {
        if let Some(b) = p.image(id, area) {
            p.shadow(b, 2.0, 16.0, 6.0, 14);
            p.image(id, b);
        }
    } else {
        let msg = if pages > 0 {
            tr!("Rendering the page...", "Preparando a página...")
        } else if failed {
            tr!("Couldn't open the manual.", "Não deu para abrir o manual.")
        } else {
            tr!("Opening the manual...", "Abrindo o manual...")
        };
        p.center(mid, area.1 + area.3 / 2.0, Ui::new(16.0, kit::LABEL), msg);
    }
    let y = h - 78.0;
    let back = p.soft((92.0, y, 130.0, 40.0), tr!("Back", "Voltar"), "B", true);
    let prev = p.soft((mid - 122.0, y, 52.0, 40.0), "←", "", page > 1);
    let next = p.soft((mid + 70.0, y, 52.0, 40.0), "→", "", page < pages);
    let count = if pages > 0 {
        tr!(format!("{page} of {pages}"), format!("{page} de {pages}"))
    } else {
        "…".to_string()
    };
    p.center(mid, y + 20.0, Ui::new(15.0, kit::INK).semi(), &count);
    (prev, next, back)
}

/// Texture key for a game's back-cover art — same derivation as
/// `cartridge_id`, a different fixed salt so it can't collide with any of
/// the other three.
fn backcover_id(sha1: &str) -> u64 {
    wheel_id(sha1) ^ 0xC2B2_AE3D_27D4_EB4F
}

/// Art resolution for locally-supplied assets, tried in order for
/// `dir/<candidate>.{png,jpg,jpeg}`:
///
/// 1. the game's canonical display title when there is one (`Tekken 3
///    (USA)`) — the No-Intro naming the DAT gives, so art downloaded under
///    the standard name finds its game no matter what the .chd is called;
/// 2. the rom's file stem — the original convention (`roms/Aladdin.chd`
///    matches `assets/cover/Aladdin.png`);
/// 3. the stem with its trailing "(...)" tags peeled one group at a time
///    ("X (USA) (Rev 1)" -> "X (USA)" -> "X"), so a single base-named art
///    file serves every variant ROM of the same game.
///
/// Antes de tudo isso vem a arte de dentro do `.poly`, quando o jogo é um.
pub(crate) fn find_local_art(dir: &Path, rom_path: &str, display: Option<&str>) -> Option<PathBuf> {
    let kind = dir.file_name()?.to_str()?;
    if let Some(inside) = crate::poly::art(Path::new(rom_path), kind) {
        return Some(inside);
    }
    let stem = Path::new(rom_path).file_stem()?.to_str()?;
    let mut candidates: Vec<String> = display.map(|d| vec![d.to_string()]).unwrap_or_default();
    candidates.push(stem.to_string());
    let mut cur = stem.to_string();
    while cur.ends_with(')') {
        match cur.rfind(" (") {
            Some(idx) => {
                cur.truncate(idx);
                candidates.push(cur.clone());
            }
            None => break,
        }
    }
    for cand in candidates {
        for ext in ["png", "jpg", "jpeg"] {
            let p = dir.join(format!("{cand}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Mark `entry` played and build its launch — shared by Enter/A confirm and
/// the panel's "Jogar" button.
fn pick_play(
    catalog: &Catalog,
    logo_dir: &Path,
    cartridge_dir: &Path,
    entry: &CatalogEntry,
) -> Pick {
    let _ = catalog.mark_played(&entry.rom.sha1);
    let wheel = find_local_art(logo_dir, &entry.rom.path, Some(&entry.title()));
    let cartridge = find_local_art(cartridge_dir, &entry.rom.path, Some(&entry.title()));
    Pick::Play {
        rom: PathBuf::from(&entry.rom.path),
        wheel,
        cartridge,
        title: Some(entry.title().into_owned()),
    }
}

/// O nome como alguém escreveria à caneta: sem o "(USA)"/"(Europe)" do
/// No-Intro e com o ", The" de volta para a frente.
pub(crate) fn handwritten_title(title: &str) -> String {
    let base = title.split(" (").next().unwrap_or(title).trim();
    let (head, tail) = base.split_once(" - ").unwrap_or((base, ""));
    let head = match head.strip_suffix(", The") {
        Some(h) => format!("The {h}"),
        None => head.to_string(),
    };
    if tail.is_empty() {
        head
    } else {
        format!("{head} - {tail}")
    }
}

/// Quebra `s` em até `max_lines` linhas de `cols` letras; a última leva
/// "..." quando não coube tudo.
pub(crate) fn wrap_lines(s: &str, cols: usize, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let fits = line.is_empty() || line.chars().count() + 1 + word.chars().count() <= cols;
        if !fits {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    for l in lines.iter_mut() {
        if l.chars().count() > cols {
            *l = l.chars().take(cols).collect();
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        let last = &mut lines[max_lines - 1];
        let keep = cols.saturating_sub(3).min(last.chars().count());
        *last = last.chars().take(keep).collect::<String>() + "...";
    }
    lines
}

/// O ano de lançamento, para o CD escrito à mão.
fn entry_year(entry: &CatalogEntry) -> Option<String> {
    entry.rom.infos.as_ref().and_then(|i| i.year.clone())
}

/// A arte que falta: uma caixa de CD transparente com um CD-R de prata
/// dentro, o nome e o ano escritos à caneta direto no disco — o disco
/// gravado, emprestado de um amigo. `seed` (do id da capa) sorteia a
/// inclinação e a cor da caneta, sempre iguais para o mesmo jogo.
#[doc(hidden)]
pub fn draw_generic_cd(
    d: &mut Screen,
    title: &str,
    year: Option<&str>,
    seed: u32,
    rect: (i32, i32, u32, u32),
) {
    const PLASTIC: (u8, u8, u8) = (146, 152, 164);
    const SPINE: (u8, u8, u8) = (104, 110, 124);
    const TRAY: (u8, u8, u8) = (44, 50, 64);
    let (rx, ry, rw, rh) = rect;
    // Caixa de CD: quase quadrada, pousada no meio do espaço.
    let s = rw.min(rh) as i32;
    if s < 24 {
        return;
    }
    let (bx, by) = (rx + (rw as i32 - s) / 2, ry + (rh as i32 - s) / 2);
    let sf = s as f32;
    let solid = |c: (u8, u8, u8)| (c.0, c.1, c.2, 255);

    // A caixa: sombra, plástico, lombada com os encaixes e o fio de luz.
    d.fill(bx + 2, by + 3, s as u32, s as u32, (0, 0, 0, 80));
    d.fill(bx, by, s as u32, s as u32, solid(PLASTIC));
    let spine = ((sf * 0.07) as i32).max(3);
    d.fill(bx, by, spine as u32, s as u32, solid(SPINE));
    for k in 0..3 {
        d.fill(
            bx + 1,
            by + (sf * (0.2 + 0.25 * k as f32)) as i32,
            (spine - 2).max(1) as u32,
            3,
            (70, 74, 86, 255),
        );
    }
    d.fill(bx, by, s as u32, 1, (255, 255, 255, 90));
    d.outline(bx, by, s as u32, s as u32, 1, (206, 212, 226, 110));
    // A bandeja escura onde o disco repousa.
    let inset = ((sf * 0.06) as i32).max(2);
    let (tx, ty) = (bx + spine + inset, by + inset);
    let (tw, th) = (s - spine - 2 * inset, s - 2 * inset);
    d.fill(tx, ty, tw as u32, th as u32, solid(TRAY));

    // O disco de prata, um degradê de cima para baixo.
    let r = (tw.min(th) as f32 * 0.47) as i32;
    let (cx, cy) = (tx + tw / 2, ty + th / 2);
    for dy in -r..=r {
        let hw = ((r * r - dy * dy) as f32).sqrt() as i32;
        let t = (dy + r) as f32 / (2 * r) as f32;
        let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
        d.fill(
            cx - hw,
            cy + dy,
            (hw * 2 + 1) as u32,
            1,
            (lerp(222, 150), lerp(226, 156), lerp(234, 172), 255),
        );
    }
    // O cubo: um anel mais claro e o furo no centro.
    let hub = (r as f32 * 0.27) as i32;
    for dy in -hub..=hub {
        let hw = ((hub * hub - dy * dy) as f32).sqrt() as i32;
        d.fill(
            cx - hw,
            cy + dy,
            (hw * 2 + 1) as u32,
            1,
            (188, 194, 208, 255),
        );
    }
    let hole = ((r as f32 * 0.1) as i32).max(1);
    for dy in -hole..=hole {
        let hw = ((hole * hole - dy * dy) as f32).sqrt() as i32;
        d.fill(cx - hw, cy + dy, (hw * 2 + 1) as u32, 1, solid(TRAY));
    }
    // O reflexo do plástico por cima do canto de cima.
    d.fill(tx, ty, tw as u32, 2, (255, 255, 255, 40));

    // A caneta: preta quase sempre, às vezes azul ou vermelha.
    let pick = |k: u32| (seed.rotate_left(k) % 1000) as f32 / 1000.0;
    let ink = match (pick(7) * 5.0) as u32 {
        0..=2 => (20, 20, 28),
        3 => (26, 46, 140),
        _ => (156, 30, 34),
    };
    let slope = (pick(3) - 0.5) * 0.12;
    let size = (r as f32 * 0.25).clamp(8.0, 26.0);
    let gap = size * 1.12;
    // O avanço médio de uma letra de `text_hand` (célula 9x20, apertada).
    let adv = size * 9.0 / 20.0 * 0.92 * 1.06;
    // A corda do disco na linha mais alta da escrita.
    let top_dy = -(r as f32) * 0.66;
    let chord = 2.0 * ((r as f32).powi(2) - top_dy.powi(2)).sqrt();
    let cols = (((chord - 8.0) / adv) as usize).max(4);
    let lines = wrap_lines(&handwritten_title(title), cols, 3);
    for (i, line) in lines.iter().enumerate() {
        let x0 = cx as f32 - chord / 2.0 + 4.0 + pick(i as u32 * 5 + 1) * 3.0;
        let y0 = cy as f32 + top_dy + i as f32 * gap;
        d.text_hand(
            (x0, y0),
            slope,
            size,
            ink,
            line,
            seed.wrapping_add(i as u32 * 977),
        );
    }
    if let Some(year) = year {
        let w = year.chars().count() as f32 * size * 9.0 / 20.0;
        d.text_hand(
            (cx as f32 - w / 2.0, cy as f32 + r as f32 * 0.5),
            slope,
            size,
            ink,
            year,
            seed ^ 0x5EED,
        );
    }
}

/// Whether `entry`'s title matches a filter query — empty matches everything,
/// otherwise a case-insensitive substring test (plan revision: "colocar
/// filtro para facilitar o encontro dos games na lista").
/// The panel's own file facts (plan revision: "o painel... muito vazio") —
/// always available straight from the scan (or, for `playtime_secs`, from
/// the per-game sidecar `runner::total_playtime_secs` already writes), no
/// DAT/local art needed, so a plain title-only game still gets a panel with
/// something in it besides two buttons. Appended after any No-Intro extras.
/// (A "jogado" row lived here once — the last-played date is already the
/// recent strip's whole job, and the row was what overflowed into the
/// panel's buttons.)
fn game_info_lines(entry: &CatalogEntry, playtime_secs: u64) -> Vec<(String, String)> {
    vec![
        (tr!("disc", "disco").to_string(), cart_size(entry.rom.size)),
        (
            tr!("total time", "tempo total").to_string(),
            format_playtime(playtime_secs),
        ),
    ]
}

/// O id fixo da textura da logo da IGDB — 0x49474442 é "IGDB" em ASCII.
/// Registrada uma vez, lida pelo cabeçalho da seção de nota.
const IGDB_ICON_IMG: u64 = 0x4947_4442;

/// O id fixo da textura do ícone "H" do HowLongToBeat — 0x484C5442 é "HLTB"
/// em ASCII. Registrada uma vez lida por todo
/// painel que tiver bloco de tempos.
const HLTB_ICON_IMG: u64 = 0x484C_5442;

/// O bloco HowLongToBeat do painel — as 4 barras do card do site (história
/// principal, + extras, completista, todos os estilos), a largura
/// proporcional contra o maior tempo do jogo. Minuto zero vale como sem
/// voto (arredondamento de jogo curtíssimo), e a cor por estilo segue o
/// site: azul, índigo, vermelho, teal.
fn hltb_bars(i: &polystnx_domain::InfosData, icon: u64) -> polystnx_platform::HltbBars {
    let estilos = [
        (
            tr!("main story", "história principal"),
            i.hltb_main,
            (52, 124, 246),
        ),
        (
            tr!("main + extras", "principal + extras"),
            i.hltb_extra,
            (86, 88, 204),
        ),
    ];
    let maior = estilos
        .iter()
        .filter_map(|(_, v, _)| v.filter(|minutos| *minutos > 0))
        .max()
        .unwrap_or(1) as f32;
    polystnx_platform::HltbBars {
        icon,
        rows: estilos
            .into_iter()
            .filter_map(|(label, minutos, color)| {
                let minutos = minutos.filter(|minutos| *minutos > 0)?;
                Some(polystnx_platform::HltbBar {
                    label: label.to_string(),
                    text: format_playtime(minutos * 60),
                    frac: minutos as f32 / maior,
                    color,
                })
            })
            .collect(),
    }
}

/// O ícone "H" registrado na `Cabinet` (uma vez só) — o bloco de tempos o
/// usa de cabeçalho, ao lado do "HowLongToBeat" dim.
fn hltb_icon_registered(cab: &mut Cabinet) -> u64 {
    if !cab.has_image(HLTB_ICON_IMG) {
        if let Ok(icon) = image::load_from_memory(crate::HLTB_ICON_PNG) {
            let icon = icon.to_rgba8();
            cab.set_image(HLTB_ICON_IMG, icon.width(), icon.height(), icon.as_raw());
        }
    }
    HLTB_ICON_IMG
}

/// O ícone "IGDB" registrado na `Cabinet` (uma vez só) — o cabeçalho da
/// bloco da nota o usa, ao lado do nome.
fn igdb_icon_registered(cab: &mut Cabinet) -> u64 {
    if !cab.has_image(IGDB_ICON_IMG) {
        if let Ok(icon) = image::load_from_memory(crate::IGDB_ICON_PNG) {
            // O logo vem no meio de um quadrado transparente de 1024 px: fica
            // só ele, já perto do tamanho em que aparece.
            let icon = icon.to_rgba8();
            let (mut x0, mut y0, mut x1, mut y1) = (icon.width(), icon.height(), 0, 0);
            for (x, y, _) in icon.enumerate_pixels().filter(|(_, _, p)| p.0[3] > 8) {
                (x0, y0) = (x0.min(x), y0.min(y));
                (x1, y1) = (x1.max(x + 1), y1.max(y + 1));
            }
            let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
            let icon = image::imageops::crop_imm(&icon, x0, y0, w, h).to_image();
            let icon = image::DynamicImage::from(icon)
                .thumbnail(128, 128)
                .to_rgba8();
            cab.set_image(IGDB_ICON_IMG, icon.width(), icon.height(), icon.as_raw());
        }
    }
    IGDB_ICON_IMG
}

/// O tamanho do disco de CD-ROM em MB ("disco: 652 MB"). Discos de PSX não
/// têm os "mask sizes" de cartucho de SNES — é o tamanho real do arquivo,
/// arredondado para cima para o MB inteiro.
fn cart_size(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    let mb = bytes.div_ceil(MIB);
    format!("{mb} MB")
}

/// Total powered-on time for a game (plan revision: "mostrar tempo total de
/// jogo") — `0` (never turned on, or never played) reads as "nunca" rather
/// than a confusing "0min".
fn format_playtime(secs: u64) -> String {
    if secs == 0 {
        return tr!("never", "nunca").to_string();
    }
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    match (h, m) {
        (0, 0) => tr!("under 1 min", "menos de 1min").to_string(),
        (0, m) => format!("{m}min"),
        (h, m) => format!("{h}h {m}min"),
    }
}

/// O id da imagem do móvel (fundo, laterais e prateleiras).
const FURNITURE_IMG: u64 = 0x4D4F_5645_4C00_0000;

/// A altura do vidro nas medidas do desenho.
pub(crate) fn glass_height(cab: &Cabinet) -> f32 {
    let (w, h) = cab.glass_size();
    kit::GLASS_W * h as f32 / w.max(1) as f32
}

/// A estante sem jogo nenhum.
fn empty_layout(cab: &Cabinet) -> Layout {
    Layout::new(glass_height(cab), 0, 0)
}

/// Pinta o móvel de `layout` e o registra como [`FURNITURE_IMG`]. Num vidro
/// pequeno, com o dobro dos pixels (telas Retina).
fn register_furniture(cab: &mut Cabinet, layout: &Layout, theme: ShelfTheme) {
    let k = cab.glass_size().0 as f32 / kit::GLASS_W;
    let k = if k < 1.6 { k * 2.0 } else { k };
    let (w, h, px) = crate::shelf_furniture::paint(layout, theme, k);
    cab.set_soft_image(FURNITURE_IMG, w, h, &px);
}

/// Um clique da janela no vidro da TV, em pixels e nas medidas do desenho.
pub(crate) fn glass_point(cab: &Cabinet, (x, y): (i32, i32)) -> Option<((i32, i32), (f32, f32))> {
    let (ox, oy) = cab.window_to_output(x, y);
    let (sx, sy) = cab.hit_screen_point(ox, oy)?;
    let k = kit::GLASS_W / cab.glass_size().0.max(1) as f32;
    Some(((sx, sy), (sx as f32 * k, sy as f32 * k)))
}

/// `roms/` has nothing in it — a friendlier landing than a hard error, since
/// an empty ROMs folder is the expected first-launch state for a portable,
/// autoexecutável app, not a misconfiguration.
fn empty_roms_screen(plat: &mut Platform, cab: &mut Cabinet, theme: ShelfTheme) -> Result<Pick> {
    let frame = crate::runner::UI_FRAME;
    let mut next = Instant::now() + frame;
    cab.set_shelf_panel(empty_shelf_panel());
    register_furniture(cab, &empty_layout(cab), theme);
    let mut refresh = Rect::new(0, 0, 1, 1);
    loop {
        let m = plat.poll_menu(MenuMode::Nav);
        if m.quit {
            return Ok(Pick::Quit);
        }
        for nav in &m.nav {
            match nav {
                MenuNav::Back => return Ok(Pick::Back),
                MenuNav::Confirm => return Ok(Pick::Refresh),
                MenuNav::Start => return Ok(Pick::Settings),
                _ => {}
            }
        }
        if let Some((x, y)) = m.click {
            let (ox, oy) = cab.window_to_output(x, y);
            cab.try_tv_click(ox, oy);
            if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                return Ok(Pick::Quit);
            }
            if cab
                .hit_screen_point(ox, oy)
                .is_some_and(|p| refresh.contains_point(p))
            {
                return Ok(Pick::Refresh);
            }
            match cab.hit_shelf_button(ox, oy) {
                Some(ShelfButton::Back) => return Ok(Pick::Back),
                Some(ShelfButton::Settings) => return Ok(Pick::Settings),
                _ => {}
            }
        }
        cab.frame_shelf(BG, |d| refresh = draw_empty(d));
        crate::runner::pace_ui(&mut next, frame, plat, cab);
    }
}

/// A estante sem jogo nenhum: as prateleiras vazias e o que fazer. Devolve
/// o botão "Atualizar".
fn draw_empty(d: &mut Screen) -> Rect {
    let mut p = d.pen(kit::GLASS_W);
    let glass = (0.0, 0.0, kit::GLASS_W, p.height());
    p.image(FURNITURE_IMG, glass);
    let (w, h) = (470.0, 212.0);
    let (x, y) = ((kit::GLASS_W - w) / 2.0, 206.0);
    p.shadow((x, y, w, h), 14.0, 22.0, 10.0, 18);
    p.border((x, y, w, h), 14.0, 1.0, kit::BTN_EDGE, PAGE_BG);
    let mid = kit::GLASS_W / 2.0;
    p.center(
        mid,
        y + 40.0,
        Ui::new(22.0, kit::INK).bold(),
        tr!("No games yet", "Nenhum jogo ainda"),
    );
    let st = Ui::new(14.5, kit::LABEL);
    let msg = tr!(
        "Put your games (.poly, .chd or .m3u) in:",
        "Coloque os jogos (.poly, .chd ou .m3u) em:"
    );
    p.center(mid, y + 78.0, st, msg);
    let dir = crate::dirs::roms_dir().display().to_string();
    let dir = match std::env::var("HOME") {
        Ok(home) if !home.is_empty() => dir.replacen(&home, "~", 1),
        _ => dir,
    };
    let st = Ui::new(14.5, kit::TEXT);
    let dir = p.ellipsize(st, &dir, w - 40.0);
    p.center(mid, y + 102.0, st, &dir);
    p.accent(
        (mid - 100.0, y + 142.0, 200.0, 46.0),
        tr!("Refresh", "Atualizar"),
        "A",
    )
}

/// A estante vazia numa foto (dev/testing).
pub fn capture_empty_preview(cab: &mut Cabinet, path: &Path) -> Result<()> {
    cab.set_shelf_panel(empty_shelf_panel());
    register_furniture(cab, &empty_layout(cab), ShelfTheme::default());
    let render = |d: &mut Screen| {
        draw_empty(d);
    };
    cab.capture_shelf(BG, render, path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

/// Marca ou desmarca o jogo como favorito, no disco e na lista em memória.
fn toggle_favorite(catalog: &Catalog, all: &mut [CatalogEntry], entry: &CatalogEntry) -> bool {
    let fav = !entry.rom.favorite;
    if catalog.set_favorite(&entry.rom.sha1, fav).is_err() {
        return false;
    }
    if let Some(row) = all.iter_mut().find(|e| e.rom.sha1 == entry.rom.sha1) {
        row.rom.favorite = fav;
    }
    true
}

/// Decodifica a capa e registra a textura dela.
fn load_cover(cab: &mut Cabinet, id: u64, path: &Path) -> bool {
    let Ok((w, h, rgba)) = decode_art(path) else {
        return false;
    };
    cab.set_image(id, w, h, &rgba);
    true
}

/// Um "Criar .poly" em andamento: copiar e conferir centenas de MB leva
/// segundos, então roda numa thread e a estante segue viva.
struct Packing {
    name: String,
    rx: Receiver<std::result::Result<(), String>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Packing {
    /// Fechar o app no meio espera acabar, para não deixar o jogo pela metade.
    fn drop(&mut self) {
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

impl Packing {
    fn start(e: &CatalogEntry) -> Self {
        let rom = PathBuf::from(&e.rom.path);
        let name = e.title().into_owned();
        let title = name.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let r = crate::poly::convert(&crate::poly::Folders::app(), &rom, &title);
            let _ = tx.send(r.map(|_| ()).map_err(|e| format!("{e:#}")));
        });
        Self {
            name,
            rx,
            worker: Some(worker),
        }
    }

    /// `Some` quando terminou; canal fechado sem resposta = a thread caiu.
    fn poll(&self) -> Option<std::result::Result<(), String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(tr!("it stopped", "a criação parou").into()))
            }
        }
    }
}

/// O manual em PDF aberto na TV: um worker decodifica as páginas sob
/// demanda; `requested` são as já pedidas.
struct ManualState {
    sha1: String,
    pages: usize,
    page: usize,
    requested: HashSet<usize>,
}

/// Sobe o worker do leitor: anuncia quantas páginas há e responde cada
/// pedido com a página pronta (0×0 quando não deu).
fn spawn_reader(
    path: PathBuf,
    sha1: String,
) -> (Receiver<crate::manual::ManualEv>, mpsc::Sender<usize>) {
    let (ev_tx, ev_rx) = mpsc::channel();
    let (req_tx, req_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let Ok(pages) = crate::manual::page_count(&path) else {
            return;
        };
        let _ = ev_tx.send(crate::manual::ManualEv::Ready {
            sha1: sha1.clone(),
            pages,
        });
        for page in req_rx {
            let (w, h, rgba) = match crate::manual::render_page(&path, page, 2048) {
                Ok(Some(img)) => (img.w, img.h, img.rgba),
                _ => (0, 0, Vec::new()),
            };
            let _ = ev_tx.send(crate::manual::ManualEv::Page {
                sha1: sha1.clone(),
                page,
                w,
                h,
                rgba,
            });
        }
    });
    (ev_rx, req_tx)
}

/// O que cada dica do pé faz quando se clica nela, na ordem do desenho.
const COVER_KEYS: [Option<MenuNav>; 7] = [
    Some(MenuNav::Confirm),
    Some(MenuNav::X),
    Some(MenuNav::Y),
    Some(MenuNav::Select),
    Some(MenuNav::Start),
    None,
    Some(MenuNav::Back),
];

/// A aba antes ou depois da atual, com volta nas pontas, entre as que o
/// painel está mostrando.
fn neighbour_tab(drawn: &[ShelfButton], now: PanelSection, next: bool) -> Option<ShelfButton> {
    let tabs: Vec<_> = drawn
        .iter()
        .filter(|b| matches!(b, ShelfButton::PanelJump(_)))
        .collect();
    let at = tabs
        .iter()
        .position(|b| **b == ShelfButton::PanelJump(now))?;
    let step = if next { 1 } else { tabs.len() - 1 };
    tabs.get((at + step) % tabs.len()).map(|b| **b)
}

/// O cartão da "sugestão da noite": o jogo sorteado e a razão, ou nada
/// quando não há jogo com ROM na estante.
type NightCard = Option<(CatalogEntry, String)>;

/// Sorteia a sugestão entre os jogos com ROM presente. `last` é o jogo do
/// cartão anterior, que não se repete em seguida.
fn night_roll(all: &[CatalogEntry], last: &NightCard, rng: &mut night_pick::Rng) -> NightCard {
    let saves = crate::dirs::saves_dir();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (pool, cands): (Vec<_>, Vec<_>) = all
        .iter()
        .filter(|e| Path::new(&e.rom.path).exists())
        .map(|e| {
            let title = crate::runner::rom_title(Path::new(&e.rom.path));
            let c = night_pick::Candidate {
                playtime_secs: crate::runner::total_playtime_secs(&saves, &title),
                last_played_at: e.rom.last_played_at,
                play_count: e.rom.play_count,
            };
            (e, c)
        })
        .unzip();
    let last = last.as_ref().map(|(e, _)| &e.rom.sha1);
    let avoid = last.and_then(|sha1| pool.iter().position(|e| e.rom.sha1 == *sha1));
    let i = night_pick::pick(&cands, now, avoid, rng)?;
    let why = night_pick::reason_text(night_pick::reason(&cands[i], now));
    Some((pool[i].clone(), why))
}

/// A busca em digitação: o texto e o teclado na tela, que aparece para quem
/// está no controle.
struct Typing {
    field: TextField,
    osk: Osk,
}

impl Typing {
    fn start(plat: &Platform, cab: &Cabinet, query: &str) -> Self {
        let mut osk = Osk::new();
        osk.begin(plat.last_input_was_pad());
        plat.start_text_input(cab);
        Self {
            field: TextField::new(query, FILTER_LIMIT, false),
            osk,
        }
    }
}

/// Show the shelf in `cab` (the one persistent window) until the player picks a
/// game or cancels. `plat` and `cab` both outlive the call.
pub fn run(
    plat: &mut Platform,
    cab: &mut Cabinet,
    catalog: &Catalog,
    opts: &ShelfOpts,
) -> Result<Pick> {
    let mut all = catalog.list(opts.order)?;
    if all.is_empty() {
        return empty_roms_screen(plat, cab, opts.theme);
    }

    let assets = crate::dirs::assets_dir();
    let cover_dir = assets.join("cover");
    let logo_dir = assets.join("logo");
    let cartridge_dir = assets.join("disc");
    let backcover_dir = assets.join("backcover");
    let manual_dir = assets.join("manual");
    // Never re-stat a game's art more than once per shelf visit — most games
    // won't have any, and disk isn't free even if it's cheap.
    let mut tried_cover: HashSet<String> = HashSet::new();
    let mut tried_logo: HashSet<String> = HashSet::new();
    let mut tried_cartridge: HashSet<String> = HashSet::new();
    let mut tried_backcover: HashSet<String> = HashSet::new();
    // A arte ampliada na TV (capa traseira ou disco) e o botão de voltar
    // dela, do quadro anterior.
    let mut zoom: Option<u64> = None;
    let mut zoom_back = Rect::new(0, 0, 1, 1);
    let mut manual: Option<ManualState> = None;
    // Vários workers podem estar vivos (a prévia da 1ª página de cada jogo e
    // o leitor aberto); todos falam `ManualEv`.
    let mut manual_channels: Vec<Receiver<crate::manual::ManualEv>> = Vec::new();
    let mut manual_tx: Option<mpsc::Sender<usize>> = None;
    // Contagem de páginas por jogo (da prévia) — o leitor nasce com ela.
    let mut manual_pages: HashMap<String, usize> = HashMap::new();
    let mut manual_preview_tried: HashSet<String> = HashSet::new();
    let mut manual_rects: ManualRects = (zoom_back, zoom_back, zoom_back);
    // O PDF do jogo em foco, resolvido uma vez por jogo.
    let mut manual_paths: HashMap<String, Option<PathBuf>> = HashMap::new();

    // O jogo escolhido, a rolagem e onde está o foco do controle.
    let mut cur = Cursor::default();
    // O móvel é repintado quando a forma da estante muda.
    let mut furniture: Option<(view::Grid, (u32, u32))> = None;
    // A rolagem da ficha do painel — volta ao começo a cada jogo novo.
    let mut panel_scroll: usize = 0;
    // A aba do painel persiste entre jogos: quem está vendo capas traseiras
    // continua nelas.
    let mut panel_section = PanelSection::Informacoes;
    let mut last_focus: Option<String> = None;
    // O "Criar .poly" em andamento (um por vez).
    let mut packing: Option<Packing> = None;
    // `query` é o filtro aplicado; `typing`, o texto em digitação.
    let mut query = opts.preset_filter.clone().unwrap_or_default();
    let mut typing: Option<Typing> = None;
    // O cartão da sugestão da noite, quando aberto.
    let mut night: Option<NightCard> = None;
    let seed = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut rng = night_pick::Rng::new(match opts.open {
        Some(_) => 7,
        None => seed.map_or(0, |d| d.as_nanos() as u64),
    });
    match opts.open {
        Some(Open::Night) => night = Some(night_roll(&all, &None, &mut rng)),
        Some(Open::Search) => {
            let mut t = Typing::start(plat, cab, &query);
            t.osk.begin(true);
            typing = Some(t);
        }
        None => {}
    }
    let mut hint_rects: Vec<Rect> = Vec::new();
    let frame = crate::runner::UI_FRAME;
    let mut next = Instant::now() + frame;
    let mut frame_no = 0u64;
    // As listas só são refeitas quando o filtro ou os favoritos mudam:
    // reordenar centenas de jogos por quadro era o maior custo da estante.
    let mut stale = true;
    let mut games: Vec<CatalogEntry> = Vec::new();
    let mut favorites: Vec<CatalogEntry> = Vec::new();
    // Quando o painel foi montado e com quê: reconstruí-lo custa ler o
    // playtime.txt, clonar infos e formatar textos, e fazia isso 60×/s com
    // o jogo parado. Só refaz quando a chave muda ou a cada 500 ms (o que
    // chega de fora — artes, manual — entra nessa janela).
    let mut panel_built: Option<(String, Instant)> = None;

    // Frames left in the "entering over the static" ease-in (§3.3), if any.
    const FADE_IN_FRAMES: u32 = 18;
    let mut fade_frame: u32 = 0;

    loop {
        frame_no += 1;
        if opts.max_frames.is_some_and(|n| frame_no > n) {
            return Ok(Pick::Quit);
        }

        if stale {
            stale = false;
            let by_title = |e: &CatalogEntry| e.title().to_lowercase();
            let wanted = query.to_lowercase();
            games = all
                .iter()
                .filter(|e| by_title(e).contains(&wanted))
                .cloned()
                .collect();
            games.sort_by_key(by_title);
            favorites.clear();
            // Favoritos só na estante sem filtro: quem busca quer achar um
            // jogo.
            if query.is_empty() {
                favorites.extend(all.iter().filter(|e| e.rom.favorite).cloned());
                favorites.sort_by_key(by_title);
                favorites.truncate(STRIP_CAP);
            }
        }
        macro_rules! list {
            ($zone:expr) => {
                match $zone {
                    Zone::Fav => &favorites,
                    Zone::All => &games,
                }
            };
        }
        let layout = Layout::new(glass_height(cab), favorites.len(), games.len());
        let sizes = Sizes {
            fav: favorites.len(),
            all: games.len(),
            cols: layout.grid.cols,
            rows: layout.grid.vis_rows,
            panel: cab.shelf_button_list().len(),
            night: opts.night_pick,
        };
        cur.settle(&sizes);
        let layout = layout.scrolled(cur.fav_first, cur.top);
        let shape = (layout.grid, cab.glass_size());
        if furniture != Some(shape) {
            register_furniture(cab, &layout, opts.theme);
            furniture = Some(shape);
        }

        let mut picked: Option<ShelfButton> = None;
        if packing.is_some() {
            // O disco está mudando de lugar: nada de jogar ou sair daqui até
            // terminar (fechar o app espera, ver `Drop`).
            if plat.poll_menu(MenuMode::Nav).quit {
                return Ok(Pick::Quit);
            }
        } else if let Some(Typing { field, osk }) = typing.as_mut() {
            let te = plat.poll_text_entry();
            let done = match osk.update(&te, field, plat) {
                OskOutcome::Quit => return Ok(Pick::Quit),
                OskOutcome::Commit => {
                    query = field.text().trim().to_string();
                    stale = true;
                    cur = Cursor::default();
                    true
                }
                OskOutcome::Cancel => true,
                OskOutcome::Editing => false,
            };
            if done {
                typing = None;
                plat.stop_text_input(cab);
            }
        } else {
            let m = plat.poll_menu(MenuMode::Nav);
            if m.quit {
                return Ok(Pick::Quit);
            }
            if let Some((x, y)) = m.click {
                let (ox, oy) = cab.window_to_output(x, y);
                cab.try_tv_click(ox, oy);
                if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                    return Ok(Pick::Quit);
                }
            }
            let click = m.click.and_then(|c| glass_point(cab, c));
            if zoom.is_some() {
                let clicked = click.is_some_and(|(px, _)| zoom_back.contains_point(px));
                if clicked || m.nav.contains(&MenuNav::Back) {
                    zoom = None;
                }
            } else if let Some(card) = night.as_ref() {
                // A joga, X (ou Y) sorteia outra, B fecha; clicar fora do
                // cartão também fecha.
                let b = view::night_boxes(glass_height(cab));
                let (mut play, mut again, mut close) = (false, false, false);
                for nav in &m.nav {
                    match nav {
                        MenuNav::Confirm if card.is_some() => play = true,
                        MenuNav::X | MenuNav::Y => again = true,
                        MenuNav::Confirm | MenuNav::Back | MenuNav::Start | MenuNav::Select => {
                            close = true
                        }
                        _ => {}
                    }
                }
                if let Some((_, at)) = click {
                    let picked = card.is_some();
                    play |= picked && view::inside(b.play, at);
                    again |= picked && view::inside(b.again, at);
                    close |= view::inside(b.close, at) || !view::inside(b.card, at);
                }
                if let (true, Some((e, _))) = (play, card) {
                    return Ok(pick_play(catalog, &logo_dir, &cartridge_dir, e));
                }
                if close {
                    night = None;
                } else if again {
                    night = Some(night_roll(&all, card, &mut rng));
                }
            } else if let Some(man) = manual.as_mut() {
                let mut close = false;
                let mut turn = 0i32;
                for nav in &m.nav {
                    match nav {
                        MenuNav::Left | MenuNav::PageUp => turn = -1,
                        MenuNav::Right | MenuNav::PageDown => turn = 1,
                        MenuNav::Back => close = true,
                        _ => {}
                    }
                }
                if let Some((px, _)) = click {
                    let (prev, next, back) = manual_rects;
                    if prev.contains_point(px) {
                        turn = -1;
                    } else if next.contains_point(px) {
                        turn = 1;
                    } else if back.contains_point(px) {
                        close = true;
                    }
                }
                if turn < 0 {
                    man.page = man.page.saturating_sub(1).max(1);
                } else if turn > 0 && man.page < man.pages {
                    man.page += 1;
                }
                if close {
                    manual = None;
                    manual_tx = None;
                }
            } else {
                let mut nav = m.nav.clone();
                // As dicas do pé também se clicam.
                if let Some((px, _)) = click {
                    let hit = hint_rects.iter().position(|r| r.contains_point(px));
                    nav.extend(hit.and_then(|i| COVER_KEYS[i]));
                }
                let mut tool = None;
                for nav in nav {
                    match cur.step(nav, &sizes) {
                        Act::None => {}
                        Act::Play => {
                            if let Some(e) = list!(cur.zone).get(cur.idx) {
                                return Ok(pick_play(catalog, &logo_dir, &cartridge_dir, e));
                            }
                        }
                        Act::Back => return Ok(Pick::Back),
                        Act::Settings => return Ok(Pick::Settings),
                        Act::ToggleFavorite => picked = Some(ShelfButton::ToggleFavorite),
                        Act::Open(t) => tool = Some(t),
                        Act::PanelButton(i) => picked = cab.shelf_button_list().get(i).copied(),
                        Act::Tab(next) => {
                            picked = neighbour_tab(&cab.shelf_button_list(), panel_section, next)
                        }
                    }
                    cur.settle(&sizes);
                }

                // Botão direito na busca: abre já colando.
                if let Some((_, at)) = m.right_click.and_then(|c| glass_point(cab, c)) {
                    if view::tool_at(&layout, at, opts.night_pick) == Some(Tool::Search) {
                        let mut t = Typing::start(plat, cab, &query);
                        if let Some(paste) = plat.paste_from_clipboard() {
                            t.field.insert_str(&paste);
                        }
                        typing = Some(t);
                    }
                }

                if let Some((x, y)) = m.click {
                    let (ox, oy) = cab.window_to_output(x, y);
                    picked = cab.hit_shelf_button(ox, oy).or(picked);
                }
                if let Some((_, at)) = click.filter(|_| picked.is_none() && tool.is_none()) {
                    tool = view::tool_at(&layout, at, opts.night_pick);
                    // O clique só escolhe; quem liga é o "Jogar" do painel.
                    if let Some(hit) = layout.hit(at).filter(|_| tool.is_none()) {
                        (cur.zone, cur.idx) = hit;
                        cur.focus = Focus::Covers;
                    }
                }
                match tool {
                    Some(Tool::Search) => typing = Some(Typing::start(plat, cab, &query)),
                    Some(Tool::Night) => night = Some(night_roll(&all, &None, &mut rng)),
                    Some(Tool::Album) => return Ok(Pick::Album),
                    Some(Tool::History) => return Ok(Pick::History),
                    Some(Tool::Refresh) => return Ok(Pick::Refresh),
                    Some(Tool::Arrow(right)) => cur.slide(right, &sizes),
                    None => {}
                }
            }
        }

        let focused: Option<&CatalogEntry> = list!(cur.zone).get(cur.idx);
        let panel_focus = match cur.focus {
            Focus::Panel(i) => cab.shelf_button_list().get(i).copied(),
            _ => None,
        };
        match picked {
            Some(ShelfButton::Play) => {
                if let Some(e) = focused {
                    return Ok(pick_play(catalog, &logo_dir, &cartridge_dir, e));
                }
            }
            Some(ShelfButton::Back) => return Ok(Pick::Back),
            Some(ShelfButton::Settings) => return Ok(Pick::Settings),
            Some(ShelfButton::PanelJump(section)) => {
                // Clicar de novo na ficha avança linha a linha (a única aba
                // que pode não caber).
                if panel_section != section {
                    panel_section = section;
                    panel_scroll = 0;
                } else if section == PanelSection::Informacoes {
                    panel_scroll += 1;
                }
            }
            Some(ShelfButton::ToggleFavorite) => {
                if let Some(e) = focused {
                    stale |= toggle_favorite(catalog, &mut all, e);
                }
            }
            // A arte da aba, ampliada na TV: decodificada de novo em
            // resolução cheia (a do painel é reduzida a 512).
            Some(hit @ (ShelfButton::Backcover | ShelfButton::Cartridge)) => {
                if let Some(e) = focused {
                    let (id, dir) = if hit == ShelfButton::Backcover {
                        (backcover_id(&e.rom.sha1), &backcover_dir)
                    } else {
                        (cartridge_id(&e.rom.sha1), &cartridge_dir)
                    };
                    let art = find_local_art(dir, &e.rom.path, Some(&e.title()));
                    if let Some(Ok((w, h, rgba))) = art.map(|p| decode_art_scaled(&p, 2048)) {
                        cab.set_image(id, w, h, &rgba);
                        zoom = Some(id);
                    }
                }
            }
            Some(ShelfButton::Manual) => {
                let path = focused.and_then(|e| {
                    let path = manual_paths.get(&e.rom.sha1).cloned().flatten()?;
                    Some((path, e.rom.sha1.clone()))
                });
                if let Some((path, sha1)) = path {
                    let (rx, tx) = spawn_reader(path, sha1.clone());
                    manual_channels.push(rx);
                    manual_tx = Some(tx);
                    manual = Some(ManualState {
                        pages: manual_pages.get(&sha1).copied().unwrap_or(0),
                        sha1,
                        page: 1,
                        requested: HashSet::new(),
                    });
                }
            }
            Some(ShelfButton::CreatePoly) => {
                if let (None, Some(e)) = (&packing, focused) {
                    packing = Some(Packing::start(e));
                }
            }
            Some(ShelfButton::Refresh) | None => {}
        }
        if let Some(done) = packing.as_ref().and_then(Packing::poll) {
            let name = packing.take().map(|p| p.name.clone()).unwrap_or_default();
            match done {
                Ok(()) => {
                    cab.push_osd(
                        &[tr!(".POLY FILE CREATED", "ARQUIVO .POLY CRIADO"), &name],
                        Duration::from_secs(4),
                    );
                    // O disco solto saiu e o `.poly` entrou: relê a pasta.
                    return Ok(Pick::Refresh);
                }
                Err(e) => {
                    log::warn!("criar .poly de {name}: {e}");
                    let why = tr!(
                        "the reason is in the log".to_string(),
                        e.chars().take(48).collect()
                    );
                    cab.push_osd(
                        &[tr!(".POLY NOT CREATED", "NÃO CRIOU O .POLY"), &why],
                        Duration::from_secs(6),
                    );
                }
            }
        }

        // As capas à vista: uma decodificação por quadro, para uma página
        // nova entrar aos poucos em vez de travar a tela. Cada jogo é
        // tentado uma vez por visita.
        'covers: for zone in [Zone::Fav, Zone::All] {
            for entry in &list!(zone)[layout.visible(zone)] {
                let id = cover_id(&entry.rom.sha1);
                if cab.has_image(id) || !tried_cover.insert(entry.rom.sha1.clone()) {
                    continue;
                }
                let art = find_local_art(&cover_dir, &entry.rom.path, Some(&entry.title()));
                if art.is_some_and(|path| load_cover(cab, id, &path)) {
                    break 'covers;
                }
            }
        }

        // A capa da sugestão, que pode estar fora da parte à vista.
        if let Some(Some((e, _))) = &night {
            let id = cover_id(&e.rom.sha1);
            if !cab.has_image(id) && tried_cover.insert(e.rom.sha1.clone()) {
                if let Some(path) = find_local_art(&cover_dir, &e.rom.path, Some(&e.title())) {
                    load_cover(cab, id, &path);
                }
            }
        }

        // Jogo novo em foco: a ficha dele começa do alto.
        let focus_key = focused.map(|e| e.rom.sha1.clone());
        if focus_key != last_focus {
            panel_scroll = 0;
            last_focus = focus_key;
        }
        if let Some(e) = focused {
            if tried_logo.insert(e.rom.sha1.clone()) {
                load_logo(cab, &logo_dir, e);
            }
            for (id, dir, tried) in [
                (
                    cartridge_id(&e.rom.sha1),
                    &cartridge_dir,
                    &mut tried_cartridge,
                ),
                (
                    backcover_id(&e.rom.sha1),
                    &backcover_dir,
                    &mut tried_backcover,
                ),
            ] {
                if cab.has_image(id) || !tried.insert(e.rom.sha1.clone()) {
                    continue;
                }
                let art = find_local_art(dir, &e.rom.path, Some(&e.title()));
                if let Some(Ok((w, h, rgba))) = art.map(|p| decode_art(&p)) {
                    cab.set_image(id, w, h, &rgba);
                }
            }
        }

        // Manual (plan revision): eventos do worker — contagem ao abrir e
        // páginas renderizadas viram texturas; a página corrente (e a
        // seguinte, de brincadeira) são pedidas assim que faltam.
        let mut live_channels = Vec::with_capacity(manual_channels.len());
        for rx in manual_channels.drain(..) {
            match rx.try_recv() {
                Ok(crate::manual::ManualEv::Ready { sha1, pages }) => {
                    manual_pages.insert(sha1.clone(), pages);
                    if let Some(m) = manual.as_mut() {
                        if m.sha1 == sha1 {
                            m.pages = pages;
                        }
                    }
                    live_channels.push(rx);
                }
                Ok(crate::manual::ManualEv::Page {
                    sha1,
                    page,
                    w,
                    h,
                    rgba,
                }) => {
                    // A textura é registrada SEMPRE (preview incluído) — o
                    // registro anterior dependia do leitor estar aberto e
                    // descartava a página do preview (plan revision: "a
                    // primeira pgina nao aparece no painel").
                    if w > 0 {
                        cab.set_image(manual_page_id(&sha1, page), w, h, &rgba);
                    }
                    if let Some(m) = manual.as_mut() {
                        if m.sha1 == sha1 {
                            m.requested.insert(page);
                        }
                    }
                    live_channels.push(rx);
                }
                // O worker morreu (fechou sem página nenhuma) — sem canal.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => live_channels.push(rx),
            }
        }
        manual_channels = live_channels;
        if let (Some(m), Some(tx)) = (manual.as_mut(), manual_tx.as_ref()) {
            if m.pages > 0 && !m.requested.contains(&m.page) {
                m.requested.insert(m.page);
                let _ = tx.send(m.page);
            }
            let next_page = m.page + 1;
            if next_page <= m.pages && !m.requested.contains(&next_page) {
                m.requested.insert(next_page);
                let _ = tx.send(next_page);
            }
        }

        // The flat side panel (plan revision — drawn by `Cabinet` itself,
        // outside the tube): whatever's focused right now, DAT extras and
        // all when the DAT had any ("se o DAT tiver informacoes do jogo,
        // preencher no painel").
        let panel_key = focused.map(|e| {
            format!(
                "{}|{:?}|{}|{:?}|{}|{}|{}{}{}|{}",
                packing.is_some(),
                panel_focus,
                e.rom.sha1,
                panel_section,
                panel_scroll,
                e.rom.favorite,
                cab.has_image(wheel_id(&e.rom.sha1)) as u8,
                cab.has_image(cartridge_id(&e.rom.sha1)) as u8,
                cab.has_image(backcover_id(&e.rom.sha1)) as u8,
                cab.has_image(manual_page_id(&e.rom.sha1, 1)) as u8,
            )
        });
        let panel_fresh = match (&panel_built, &panel_key) {
            (Some((k, at)), Some(now_key)) => {
                k == now_key && at.elapsed() < std::time::Duration::from_millis(500)
            }
            _ => false,
        };
        let shelf_panel = if panel_fresh {
            None
        } else {
            panel_built = panel_key.map(|k| (k, Instant::now()));
            Some(match focused {
                Some(e) => {
                    let wid = wheel_id(&e.rom.sha1);
                    let cid = cartridge_id(&e.rom.sha1);
                    let bid = backcover_id(&e.rom.sha1);
                    let save_title = crate::runner::rom_title(Path::new(&e.rom.path));
                    let playtime =
                        crate::runner::total_playtime_secs(&crate::dirs::saves_dir(), &save_title);
                    // A tabela única embutida (serial → tudo): lançamento,
                    // editora, região e nota da IGDB — sem DAT, sem rede.
                    let infos = &e.rom.infos;
                    let mut info: Vec<(String, String)> = Vec::new();
                    if let Some(i) = infos {
                        // o lançamento vai pelo campo `release` do painel
                        if let Some(editora) = &i.publisher {
                            info.push((tr!("publisher", "editora").to_string(), editora.clone()));
                        }
                        if let Some(regiao) = &i.region {
                            if regiao != "outra" {
                                info.push((tr!("region", "região").to_string(), regiao.clone()));
                            }
                        }
                    }
                    let release = infos.as_ref().and_then(|i| i.year.clone());
                    info.extend(game_info_lines(e, playtime));
                    // O bloco HowLongToBeat no fim da aba — os tempos vêm da
                    // própria tabela única (nada de rede); jogo fora dela não
                    // ganha bloco nenhum.
                    // A seção de nota da IGDB + o HowLongToBeat, ambos da
                    // tabela única — o HLTB fecha o painel.
                    let igdb = infos
                        .as_ref()
                        .and_then(|i| i.nota.clone())
                        .filter(|nota| !nota.is_empty())
                        .map(|nota| polystnx_platform::IgdbSection {
                            icon: igdb_icon_registered(cab),
                            nota: format!("{nota} / 100"),
                        });
                    let hltb = infos
                        .as_ref()
                        .map(|i| hltb_bars(i, hltb_icon_registered(cab)));
                    let manual_path = manual_paths
                        .entry(e.rom.sha1.clone())
                        .or_insert_with(|| find_local_manual(&manual_dir, &e.rom.path))
                        .clone();
                    // Preview: contagem + primeira página decodificadas uma vez
                    // por jogo — a aba manual as mostra como as artes mostram
                    // capa/cartucho (plan revision).
                    if let Some(preview_path) = &manual_path {
                        if manual_preview_tried.insert(e.rom.sha1.clone()) {
                            let (ev_tx, ev_rx) = mpsc::channel();
                            let preview_path = preview_path.clone();
                            let preview_sha1 = e.rom.sha1.clone();
                            std::thread::spawn(move || {
                                let pages = crate::manual::page_count(&preview_path).unwrap_or(0);
                                let _ = ev_tx.send(crate::manual::ManualEv::Ready {
                                    sha1: preview_sha1.clone(),
                                    pages,
                                });
                                if let Ok(Some(img)) =
                                    crate::manual::render_page(&preview_path, 1, 512)
                                {
                                    let _ = ev_tx.send(crate::manual::ManualEv::Page {
                                        sha1: preview_sha1.clone(),
                                        page: 1,
                                        w: img.w,
                                        h: img.h,
                                        rgba: img.rgba,
                                    });
                                }
                            });
                            manual_channels.push(ev_rx);
                        }
                    }
                    ShelfPanelInfo {
                        title: e.title().into_owned(),
                        logo_img: cab.has_image(wid).then_some(wid),
                        play: true,
                        cartridge_img: cab.has_image(cid).then_some(cid),
                        backcover_img: cab.has_image(bid).then_some(bid),
                        release,
                        info,
                        section: panel_section,
                        scroll: panel_scroll,
                        favorite: Some(e.rom.favorite),
                        create_poly: (!polystnx_domain::is_poly(Path::new(&e.rom.path)))
                            .then_some(packing.is_some()),
                        manual_first_page: manual_path
                            .is_some()
                            .then(|| manual_page_id(&e.rom.sha1, 1)),
                        igdb,
                        hltb,
                        focus: panel_focus,
                    }
                }
                None => ShelfPanelInfo {
                    title: tr!("no games found", "nenhum jogo encontrado").to_string(),
                    section: panel_section,
                    focus: panel_focus,
                    ..empty_shelf_panel()
                },
            })
        };
        if let Some(shelf_panel) = shelf_panel {
            cab.set_shelf_panel(shelf_panel);
        }

        let page_ready = manual
            .as_ref()
            .is_some_and(|m| cab.has_image(manual_page_id(&m.sha1, m.page)));
        let count = match (games.len(), query.is_empty()) {
            (1, true) => tr!("1 game", "1 jogo").to_string(),
            (n, true) => tr!(format!("{n} games"), format!("{n} jogos")),
            (n, false) => tr!(
                format!("{n} of {} games", all.len()),
                format!("{n} de {} jogos", all.len())
            ),
        };
        let render = |d: &mut Screen| {
            if let Some(m) = &manual {
                manual_rects = draw_manual_view(d, &m.sha1, m.page, m.pages, page_ready, false);
                return;
            }
            let mut p = d.pen(kit::GLASS_W);
            let header = match cur.focus {
                Focus::Header(tool) => Some(tool),
                _ => None,
            };
            let draft = typing.as_ref().map(|t| t.field.text());
            view::draw_header(
                &mut p,
                &layout,
                &count,
                &query,
                draft,
                header,
                opts.night_pick,
            );
            let glass = (0.0, 0.0, kit::GLASS_W, p.height());
            p.image(FURNITURE_IMG, glass);
            for zone in [Zone::Fav, Zone::All] {
                for i in layout.visible(zone) {
                    let e = &list!(zone)[i];
                    let year = entry_year(e);
                    let cover = Cover {
                        id: cover_id(&e.rom.sha1),
                        title: &e.title(),
                        year: year.as_deref(),
                        selected: (cur.zone, cur.idx) == (zone, i),
                        favorite: e.rom.favorite,
                    };
                    view::draw_cover(d, &layout, (zone, i), &cover, opts.theme);
                }
            }
            let mut p = d.pen(kit::GLASS_W);
            if games.is_empty() {
                let st = Ui::new(17.0, kit::LABEL);
                let msg = p.ellipsize(
                    st,
                    &tr!(
                        format!("No games match “{query}”"),
                        format!("Nenhum jogo com “{query}”")
                    ),
                    600.0,
                );
                p.center(kit::GLASS_W / 2.0, 320.0, st, &msg);
            }
            view::draw_scroll(&mut p, &layout);
            let mid = p.height() - 27.0;
            let hints: &[(&[&str], &str)] = if typing.is_some() {
                &[
                    (&["Enter"], tr!("search", "buscar")),
                    (&["Esc"], tr!("cancel", "cancelar")),
                ]
            } else {
                match cur.focus {
                    Focus::Covers => &[
                        (&["A"], tr!("play", "jogar")),
                        (&["X"], tr!("favorite", "favorito")),
                        (&["Y"], tr!("album", "álbum")),
                        (&["⧉"], tr!("history", "histórico")),
                        (&["☰"], tr!("settings", "config.")),
                        (&["L1 R1"], tr!("page", "página")),
                        (&["B"], tr!("back", "voltar")),
                    ],
                    Focus::Header(_) => &[
                        (&["↔"], tr!("choose", "escolhe")),
                        (&["A"], tr!("open", "abre")),
                        (&["↓"], tr!("back to the games", "volta aos jogos")),
                        (&["☰"], tr!("settings", "config.")),
                    ],
                    Focus::Panel(_) => &[
                        (&["↕"], tr!("choose", "escolhe")),
                        (&["A"], tr!("open", "abre")),
                        (&["←"], tr!("back to the games", "volta aos jogos")),
                        (&["L2 R2"], tr!("tab", "aba")),
                    ],
                }
            };
            let rects = view::draw_hints(&mut p, mid, hints);
            let clickable = typing.is_none() && cur.focus == Focus::Covers;
            hint_rects = if clickable { rects } else { Vec::new() };
            if let Some(Typing { field, osk }) = &typing {
                let area = (kit::GLASS_W, p.height());
                osk.draw(
                    &mut p,
                    area,
                    field,
                    tr!("search by title", "buscar por título"),
                );
            }
            if let Some(card) = &night {
                let pick = card
                    .as_ref()
                    .map(|(e, why)| (e, e.title(), entry_year(e), why));
                let cover = pick.as_ref().map(|(e, title, year, why)| {
                    let cover = Cover {
                        id: cover_id(&e.rom.sha1),
                        title,
                        year: year.as_deref(),
                        selected: false,
                        favorite: false,
                    };
                    (cover, why.as_str())
                });
                view::draw_night(d, cover.as_ref().map(|(c, why)| (c, *why)));
            }
        };

        if let (Some(path), true) = (&opts.shot, opts.max_frames == Some(frame_no)) {
            cab.capture_shelf(BG, render, path)?;
            return Ok(Pick::Quit);
        }
        // A arte ampliada toma o vidro; o painel continua ao lado. Vindo de
        // um jogo, a estante entra por cima da tela sem sinal.
        if let Some(img) = zoom {
            zoom_back = cab.frame_image_zoom(img, tr!("Back", "Voltar"));
        } else {
            match opts.fade_in {
                Some(level) if fade_frame < FADE_IN_FRAMES => {
                    fade_frame += 1;
                    let alpha = (fade_frame as f32 / FADE_IN_FRAMES as f32) * SHELF_ALPHA;
                    cab.frame_shelf_fade_in(BG, render, level, alpha);
                }
                _ => cab.frame_shelf_fade_in(BG, render, idle::RESTING_STATIC, SHELF_ALPHA),
            }
        }

        crate::runner::pace_ui(&mut next, frame, plat, cab);
    }
}

/// A simple, scrollable ranking of every game with any recorded playtime,
/// most time played first (plan revision: "colocar um botao para historico
/// listando os jogos mais jogados em todo periodo") — the shelf's own
/// "Histórico" button. Clicking a row selects it and the panel's "Jogar"
/// launches it, same as the shelf's own grid; "Voltar" here means "back to the shelf", not all the way to idle
/// (the caller, `polystnx.rs`'s main loop, treats this call's `Pick::Back`
/// that way, same as it already special-cases `Pick::Settings`).
pub fn run_history(plat: &mut Platform, cab: &mut Cabinet, catalog: &Catalog) -> Result<Pick> {
    let logo_dir = crate::dirs::assets_dir().join("logo");
    let cartridge_dir = crate::dirs::assets_dir().join("disc");
    let ranked = ranked_by_playtime(catalog)?;

    let mut sel: usize = 0;
    let mut top: usize = 0;
    let frame = crate::runner::UI_FRAME;
    let mut next = Instant::now() + frame;
    let mut hint_rects: Vec<Rect> = Vec::new();

    // A linha que o painel mostra agora.
    let mut shown: Option<usize> = None;
    cab.set_shelf_panel(empty_shelf_panel());

    loop {
        if sel >= ranked.len() {
            sel = ranked.len().saturating_sub(1);
        }
        if let Some((e, _)) = ranked.get(sel).filter(|_| shown != Some(sel)) {
            let panel = history_panel(cab, &logo_dir, e);
            cab.set_shelf_panel(panel);
            shown = Some(sel);
        }

        let m = plat.poll_menu(MenuMode::Nav);
        if m.quit {
            return Ok(Pick::Quit);
        }
        for nav in &m.nav {
            match nav {
                MenuNav::Up => sel = sel.saturating_sub(1),
                MenuNav::Down if sel + 1 < ranked.len() => sel += 1,
                MenuNav::PageUp => sel = sel.saturating_sub(VISIBLE),
                MenuNav::PageDown => sel = (sel + VISIBLE).min(ranked.len().saturating_sub(1)),
                MenuNav::Home => sel = 0,
                MenuNav::End => sel = ranked.len().saturating_sub(1),
                MenuNav::Back => return Ok(Pick::Back),
                MenuNav::Start => return Ok(Pick::Settings),
                MenuNav::Confirm => {
                    if let Some((e, _)) = ranked.get(sel) {
                        return Ok(pick_play(catalog, &logo_dir, &cartridge_dir, e));
                    }
                }
                _ => {}
            }
        }
        top = scroll_to(top, sel, ranked.len());

        if let Some((x, y)) = m.click {
            let (ox, oy) = cab.window_to_output(x, y);
            cab.try_tv_click(ox, oy);
            if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                return Ok(Pick::Quit);
            }
            if let Some(hit) = cab.hit_shelf_button(ox, oy) {
                match hit {
                    ShelfButton::Play => {
                        if let Some((e, _)) = ranked.get(sel) {
                            return Ok(pick_play(catalog, &logo_dir, &cartridge_dir, e));
                        }
                    }
                    ShelfButton::Back => return Ok(Pick::Back),
                    ShelfButton::Settings => return Ok(Pick::Settings),
                    ShelfButton::Refresh => return Ok(Pick::Refresh),
                    // The history screen's panel never has any per-game
                    // content, so it never scrolls (and never has a back
                    // cover to enlarge).
                    ShelfButton::Backcover | ShelfButton::Cartridge | ShelfButton::Manual => {}
                    ShelfButton::ToggleFavorite | ShelfButton::CreatePoly => {}
                    ShelfButton::PanelJump(_) => {}
                }
            } else if let Some((px, (gx, gy))) = glass_point(cab, (x, y)) {
                if hint_rects.last().is_some_and(|r| r.contains_point(px)) {
                    return Ok(Pick::Back);
                }
                if let Some(i) = list_row_at(gx, gy, top, ranked.len()) {
                    sel = i;
                }
            }
        }

        cab.frame_shelf(PAGE_BG, |d| {
            hint_rects = draw_history_list(d, &ranked, top, Some(sel));
        });
        crate::runner::pace_ui(&mut next, frame, plat, cab);
    }
}

/// Headless preview of the history screen (dev/testing) — same setup as
/// `run_history`, one frame captured through the tube instead of a live loop.
pub fn capture_history_preview(cab: &mut Cabinet, catalog: &Catalog, path: &Path) -> Result<()> {
    let ranked = ranked_by_playtime(catalog)?;
    let logo_dir = crate::dirs::assets_dir().join("logo");
    let panel = match ranked.first() {
        Some((e, _)) => history_panel(cab, &logo_dir, e),
        None => empty_shelf_panel(),
    };
    cab.set_shelf_panel(panel);
    let render = |d: &mut Screen| {
        draw_history_list(d, &ranked, 0, Some(0));
    };
    cab.capture_shelf(PAGE_BG, render, path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

/// O painel do histórico: a logo (ou o título) do jogo da linha e o "Jogar".
fn history_panel(cab: &mut Cabinet, logo_dir: &Path, e: &CatalogEntry) -> ShelfPanelInfo {
    load_logo(cab, logo_dir, e);
    let id = wheel_id(&e.rom.sha1);
    ShelfPanelInfo {
        title: e.title().into_owned(),
        logo_img: cab.has_image(id).then_some(id),
        play: true,
        ..empty_shelf_panel()
    }
}

/// Every scanned game with `total_playtime_secs > 0`, most time played
/// first — a game never (knowingly) turned on doesn't clutter a "most
/// played" ranking.
fn ranked_by_playtime(catalog: &Catalog) -> Result<Vec<(CatalogEntry, u64)>> {
    let saves_dir = crate::dirs::saves_dir();
    let mut ranked: Vec<(CatalogEntry, u64)> = catalog
        .list(Order::Name)?
        .into_iter()
        .map(|e| {
            let title = crate::runner::rom_title(Path::new(&e.rom.path));
            let secs = crate::runner::total_playtime_secs(&saves_dir, &title);
            (e, secs)
        })
        .filter(|(_, secs)| *secs > 0)
        .collect();
    ranked.sort_by_key(|(_, secs)| std::cmp::Reverse(*secs));
    Ok(ranked)
}

/// A blank flat panel — just the Voltar/Configuracoes buttons, no game
/// focused.
pub(crate) fn empty_shelf_panel() -> ShelfPanelInfo {
    ShelfPanelInfo {
        section: PanelSection::Informacoes,
        manual_first_page: None,
        title: String::new(),
        logo_img: None,
        play: false,
        cartridge_img: None,
        backcover_img: None,
        release: None,
        info: Vec::new(),
        scroll: 0,
        favorite: None,
        create_poly: None,
        igdb: None,
        hltb: None,
        focus: None,
    }
}

/// O histórico: os jogos com tempo de jogo, do mais jogado ao menos. Devolve
/// onde ficaram as dicas do pé (a última é o "voltar").
fn draw_history_list(
    d: &mut Screen,
    ranked: &[(CatalogEntry, u64)],
    top: usize,
    sel: Option<usize>,
) -> Vec<Rect> {
    let mut p = d.pen(kit::GLASS_W);
    let (x, y0, w) = LIST;
    draw_title(
        &mut p,
        tr!("HISTORY", "HISTÓRICO"),
        tr!("most played", "mais jogados"),
    );
    let foot = p.height() - 50.0;
    if ranked.is_empty() {
        let st = Ui::new(16.0, kit::LABEL);
        p.text(
            x,
            y0 + 12.0,
            st,
            tr!(
                "No game has any recorded time yet.",
                "Nenhum jogo tem tempo registrado ainda."
            ),
        );
        return view::draw_hints(&mut p, foot, &[(&["B"], tr!("back", "voltar"))]);
    }
    let most = ranked[0].1.max(1) as f32;
    for (i, (entry, secs)) in ranked.iter().enumerate().skip(top).take(VISIBLE) {
        let y = y0 + (i - top) as f32 * ROW_STEP;
        let mid = y + ROW_H / 2.0;
        if sel == Some(i) {
            draw_lit_row(&mut p, y);
        }
        p.right(
            x + 38.0,
            mid,
            Ui::new(15.0, kit::CAPTION),
            &(i + 1).to_string(),
        );
        // A barra compara com o mais jogado.
        let (bx, bw) = (x + w - 16.0 - 90.0 - 150.0, 140.0);
        p.rr((bx, mid - 2.5, bw, 5.0), 2.5, kit::hex(0x3a3631));
        let part = (bw * *secs as f32 / most).max(5.0);
        p.rr((bx, mid - 2.5, part, 5.0), 2.5, kit::BLUE);
        let time = format_playtime(*secs);
        p.right(x + w - 16.0, mid, Ui::new(15.0, kit::INK), &time);
        let st = Ui::new(16.0, kit::hex(0xe8e3db));
        let title = p.ellipsize(st, &entry.title(), bx - x - 54.0 - 18.0);
        p.mid(x + 54.0, mid, st, &title);
    }
    draw_list_scroll(&mut p, top, ranked.len());
    let hints: [(&[&str], &str); 3] = [
        (&["↕"], tr!("row", "linha")),
        (&["A"], tr!("play", "jogar")),
        (&["B"], tr!("back", "voltar")),
    ];
    view::draw_hints(&mut p, foot, &hints)
}

/// Registra a logo do jogo, com o contorno claro se ela for escura. Sem
/// arte, ou já registrada, não faz nada.
fn load_logo(cab: &mut Cabinet, dir: &Path, e: &CatalogEntry) {
    let id = wheel_id(&e.rom.sha1);
    if cab.has_image(id) {
        return;
    }
    let art = find_local_art(dir, &e.rom.path, Some(&e.title()));
    if let Some(Ok((w, h, rgba))) = art.map(|p| decode_art(&p)) {
        let (w, h, rgba) = crate::logo::prepare(w, h, rgba);
        cab.set_soft_image(id, w, h, &rgba);
    }
}

/// Decode a cover or logo PNG/JPEG to tightly-packed RGBA, downscaled for
/// memory (covers feed 200x150 tiles, logos a ~340px panel slot — 512 covers
/// both at >2x and keeps alpha for transparent logos).
fn decode_art(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    decode_art_scaled(path, 512)
}

/// Same decode, with an explicit size cap — the back cover's zoomed view
/// re-decodes at full resolution so the enlargement stays crisp.
pub(crate) fn decode_art_scaled(path: &Path, max: u32) -> Result<(u32, u32, Vec<u8>)> {
    let img = crate::imgutil::open_limited(path, crate::imgutil::ART_MAX_SIDE)?
        .thumbnail(max, max)
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((w, h, img.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::find_local_art;

    #[test]
    fn find_local_manual_accepts_image_folder_and_falls_back_on_name() {
        let root =
            std::env::temp_dir().join(format!("polystnx-shelf-manual-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Game (USA)")).unwrap();
        std::fs::write(root.join("Game (USA)/001.jpg"), b"x").unwrap();
        std::fs::write(root.join("Solo.png"), b"x").unwrap();
        std::fs::create_dir_all(root.join("Vazia")).unwrap();
        let g = super::find_local_manual(&root, "/roms/Game (USA) (Rev 1).chd").unwrap();
        assert!(g.ends_with("Game (USA)"));
        let s = super::find_local_manual(&root, "Solo.chd").unwrap();
        assert!(s.ends_with("Solo.png"));
        assert!(super::find_local_manual(&root, "Vazia.chd").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_art_for_variant_roms_via_the_base_name() {
        let dir = std::env::temp_dir().join(format!("shelf-art-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let base = dir.join("Killer Instinct (USA).jpg");
        std::fs::write(&base, b"jpg").unwrap();

        // Exact stem hits.
        let hit = find_local_art(&dir, "/x/Killer Instinct (USA).sfc", None).unwrap();
        assert_eq!(hit, base);
        // A variant ROM ("Rev 1") peels tags down to the base-named file.
        let hit = find_local_art(&dir, "/x/Killer Instinct (USA) (Rev 1).sfc", None).unwrap();
        assert_eq!(hit, base);

        // PNG wins over JPG for the same stem.
        std::fs::write(dir.join("Killer Instinct (USA).png"), b"png").unwrap();
        let hit = find_local_art(&dir, "/x/Killer Instinct (USA).sfc", None).unwrap();
        assert_eq!(hit.extension().unwrap(), "png");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_found_leaves_none() {
        let dir = std::env::temp_dir().join(format!("shelf-art-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            find_local_art(&dir, "/x/Missing Game (USA).sfc", None),
            None
        );
        // A stem that only shares a prefix must not match anything.
        std::fs::write(dir.join("Game (USA).jpg"), b"x").unwrap();
        assert_eq!(find_local_art(&dir, "/x/Gam.sfc", None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod cart_tests {
    use super::*;

    #[test]
    fn cart_size_shows_the_disc_mb() {
        let mib = 1024 * 1024;
        // Discos de PSX: o tamanho real do arquivo, em MB inteiros.
        assert_eq!(cart_size(652 * mib + 4096), "653 MB"); // Tekken 3 (Track 1 ~652 MB)
        assert_eq!(cart_size(mib), "1 MB");
        assert_eq!(cart_size(0), "0 MB");
    }
}

#[cfg(test)]
mod generic_art_tests {
    use super::{handwritten_title, wrap_lines};

    #[test]
    fn handwritten_title_drops_tags_and_fronts_the_article() {
        assert_eq!(handwritten_title("Tekken 3 (USA)"), "Tekken 3");
        assert_eq!(
            handwritten_title("Resident Evil 2 - Dual Shock Ver. (USA) (Disc 1)"),
            "Resident Evil 2 - Dual Shock Ver."
        );
        assert_eq!(
            handwritten_title("Legend of Dragoon, The (USA)"),
            "The Legend of Dragoon"
        );
    }

    #[test]
    fn wrap_lines_breaks_on_words_and_marks_the_overflow() {
        assert_eq!(wrap_lines("Crash Bandicoot", 8, 3), ["Crash", "Bandicoo"]);
        assert_eq!(
            wrap_lines("Final Fantasy VII International Edition", 8, 2),
            ["Final", "Fanta..."]
        );
    }
}
