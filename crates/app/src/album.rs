//! O álbum: todos os prints guardados, de todos os jogos, numa página de
//! couro escuro — fotos em papel de polaroide com o nome escrito embaixo.
//!
//! Os prints vivem em `notes/<jogo>/NN.png` (até 15 por jogo) e os nomes em
//! `notes/<jogo>/slots.json`. Esta tela só lê, nada aqui grava no disco.
//!
//! O direcional move, A abre a foto grande, B volta, L1/R1 trocam o jogo (na
//! foto grande, passam as fotos). As imagens são decodificadas numa thread;
//! só as que estão à vista (e as vizinhas da foto grande) são pedidas.

use polystnx_platform::tr;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::Result;
use polystnx_platform::kit::{self, Box4, Pen};
use polystnx_platform::{
    Cabinet, MenuMode, MenuNav, Platform, Screen, ShelfButton, Ui, WindowButton,
};

use crate::shelf::{self, Pick};

const LEATHER: kit::Rgb = (38, 29, 25);
const STITCH: kit::Rgb = (96, 72, 54);
const PAPER: kit::Rgb = (244, 240, 228);
const PHOTO_BG: kit::Rgb = (16, 16, 20);
const HAND: kit::Rgb = (38, 40, 70);
const PRINTED: kit::Rgb = (110, 104, 96);
const DIM: kit::Rgb = (170, 150, 130);
const TEXT: kit::Rgb = (236, 226, 210);
const HILITE: kit::Rgb = (240, 200, 80);

const MARGIN: f32 = 28.0;
const HEADER_H: f32 = 28.0;
/// A altura da legenda dos botões, no pé.
const LEGEND_H: f32 = 30.0;
/// A borda branca da polaroide e a faixa embaixo da foto.
const BORDER: f32 = 7.0;
const STRIP_H: f32 = 42.0;
/// Texturas criadas por quadro.
const UPLOADS_PER_FRAME: usize = 4;
/// Quantas fotos ficam na memória antes de soltar as que saíram da vista.
const KEEP: usize = 48;
/// Prefixo dos ids de textura do álbum, longe dos das capas.
const ID_BASE: u64 = 0xA1B0_0000_0000_0000;

/// O id da textura de um print: caminho e data, não a posição na lista — um
/// print novo desloca os índices, e um regravado ganha id novo.
fn print_id(p: &Print) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    p.path.hash(&mut h);
    p.mtime.hash(&mut h);
    ID_BASE | (h.finish() & 0x0000_FFFF_FFFF_FFFF)
}

/// Um print guardado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    /// Nome da pasta do jogo (o título já saneado).
    pub game: String,
    pub slot: u8,
    pub path: PathBuf,
    /// Legenda (vazia = sem legenda).
    pub caption: String,
    /// Segundos desde a época (mtime do arquivo).
    pub mtime: u64,
}

/// `"07.png"` -> `Some(7)`; qualquer outra coisa (ou fora de 1..=15) `None`.
fn parse_slot_file(name: &str) -> Option<u8> {
    let stem = name.strip_suffix(".png")?;
    if stem.len() != 2 || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    stem.parse().ok().filter(|n| (1..=15).contains(n))
}

/// As legendas de `slots.json` (`{"slots": {"3": {"label": "chefe"}}}`),
/// tolerante como o resto: JSON ruim = sem legendas.
fn parse_captions(json: &str) -> BTreeMap<u8, String> {
    let mut out = BTreeMap::new();
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else {
        return out;
    };
    if let Some(slots) = v.get("slots").and_then(|s| s.as_object()) {
        for (k, meta) in slots {
            let label = meta.get("label").and_then(|l| l.as_str()).unwrap_or("");
            if let (Ok(n), false) = (k.parse::<u8>(), label.trim().is_empty()) {
                out.insert(n, label.trim().to_string());
            }
        }
    }
    out
}

/// Todos os prints sob `notes_dir`, o mais novo primeiro.
pub fn list_prints(notes_dir: &Path) -> Vec<Print> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(notes_dir) else {
        return out;
    };
    for d in dirs.flatten() {
        let dir = d.path();
        if !dir.is_dir() {
            continue;
        }
        let game = d.file_name().to_string_lossy().into_owned();
        let captions = std::fs::read_to_string(dir.join("slots.json"))
            .map(|s| parse_captions(&s))
            .unwrap_or_default();
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        for f in files.flatten() {
            let Some(slot) = parse_slot_file(&f.file_name().to_string_lossy()) else {
                continue;
            };
            let mtime = f
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            out.push(Print {
                game: game.clone(),
                slot,
                path: f.path(),
                caption: captions.get(&slot).cloned().unwrap_or_default(),
                mtime,
            });
        }
    }
    out.sort_by(|a, b| {
        b.mtime
            .cmp(&a.mtime)
            .then_with(|| a.game.cmp(&b.game))
            .then(a.slot.cmp(&b.slot))
    });
    out
}

/// Os jogos que têm print, em ordem alfabética (sem diferenciar caixa).
fn games_of(prints: &[Print]) -> Vec<String> {
    let mut g: Vec<String> = prints.iter().map(|p| p.game.clone()).collect();
    g.sort_by_cached_key(|s| s.to_lowercase());
    g.dedup();
    g
}

/// `AAAA-MM-DD` de um instante Unix (UTC) — algoritmo de dias civis.
fn civil_date(epoch: u64) -> (i64, u32, u32) {
    let z = (epoch / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

fn format_date(epoch: u64) -> String {
    let (y, m, d) = civil_date(epoch);
    format!("{d:02}/{m:02}/{y:04}")
}

struct AlbumState {
    prints: Vec<Print>,
    games: Vec<String>,
    /// `None` = todos os jogos; `Some(i)` = só `games[i]`.
    filter: Option<usize>,
    /// Posição na lista visível (não em `prints`).
    cursor: usize,
    /// Primeira linha da grade visível na tela.
    top_row: usize,
    /// Foto grande aberta.
    viewing: bool,
}

impl AlbumState {
    fn new(prints: Vec<Print>) -> Self {
        let games = games_of(&prints);
        Self {
            prints,
            games,
            filter: None,
            cursor: 0,
            top_row: 0,
            viewing: false,
        }
    }

    /// Índices (em `prints`) dos prints que o filtro deixa passar.
    fn visible(&self) -> Vec<usize> {
        self.prints
            .iter()
            .enumerate()
            .filter(|(_, p)| self.filter.is_none_or(|g| self.games[g] == p.game))
            .map(|(i, _)| i)
            .collect()
    }

    /// O print sob o cursor (índice em `prints`).
    fn current(&self) -> Option<usize> {
        self.visible().get(self.cursor).copied()
    }

    /// Anda o filtro `dir` passos pelo ciclo "todos, jogo 1, jogo 2, ..".
    fn cycle_filter(&mut self, dir: i32) {
        let n = self.games.len() as i32 + 1;
        let cur = self.filter.map_or(0, |g| g as i32 + 1);
        let next = (cur + dir).rem_euclid(n);
        self.filter = (next > 0).then(|| (next - 1) as usize);
        self.cursor = 0;
        self.top_row = 0;
        self.viewing = false;
    }

    /// Move o cursor da grade `dx` colunas / `dy` linhas; trava nas pontas
    /// (descer para uma última linha curta cai no último print).
    fn move_cursor(&mut self, dx: i32, dy: i32, cols: usize) {
        let len = self.visible().len();
        if len == 0 {
            return;
        }
        let step = dx + dy * cols as i32;
        let target = (self.cursor as i32 + step).clamp(0, len as i32 - 1);
        self.cursor = target as usize;
    }

    fn home_end(&mut self, end: bool) {
        let len = self.visible().len();
        self.cursor = if end { len.saturating_sub(1) } else { 0 };
    }

    /// Passa a foto grande `dir` posições (dá a volta nas pontas).
    fn step_view(&mut self, dir: i32) {
        let len = self.visible().len() as i32;
        if len > 0 {
            self.cursor = (self.cursor as i32 + dir).rem_euclid(len) as usize;
        }
    }

    /// Mantém a linha do cursor dentro da janela de `vis_rows` linhas.
    fn scroll_to_cursor(&mut self, cols: usize, vis_rows: usize) {
        let row = self.cursor / cols.max(1);
        if row < self.top_row {
            self.top_row = row;
        } else if row >= self.top_row + vis_rows {
            self.top_row = row + 1 - vis_rows;
        }
    }

    fn filter_label(&self) -> &str {
        match self.filter {
            None => tr!("all games", "todos os jogos"),
            Some(g) => &self.games[g],
        }
    }
}

/// A grade nas medidas do vidro.
#[derive(Debug, Clone, Copy)]
struct Layout {
    h: f32,
    cols: usize,
    vis_rows: usize,
    y0: f32,
    cell_w: f32,
    cell_h: f32,
}

fn layout(h: f32) -> Layout {
    let cols = 5;
    let cell_w = (kit::GLASS_W - MARGIN * 2.0) / cols as f32;
    let photo_h = (cell_w - 10.0 - BORDER * 2.0) * 0.75;
    let cell_h = photo_h + BORDER + STRIP_H + 12.0;
    let y0 = MARGIN + HEADER_H + 6.0;
    let room = h - y0 - MARGIN - LEGEND_H + 14.0;
    Layout {
        h,
        cols,
        vis_rows: (room / cell_h).max(1.0) as usize,
        y0,
        cell_w,
        cell_h,
    }
}

impl Layout {
    /// A polaroide da célula (fileira, coluna) à vista.
    fn polaroid(&self, row: usize, col: usize) -> Box4 {
        let x = MARGIN + col as f32 * self.cell_w + 5.0;
        let y = self.y0 + row as f32 * self.cell_h + 4.0;
        (x, y, self.cell_w - 10.0, self.cell_h - 12.0)
    }

    /// O print sob um ponto, com a grade rolada até `top_row`.
    fn cell_at(&self, (x, y): (f32, f32), top_row: usize, len: usize) -> Option<usize> {
        if x < MARGIN || y < self.y0 {
            return None;
        }
        let col = ((x - MARGIN) / self.cell_w) as usize;
        let row = ((y - self.y0) / self.cell_h) as usize;
        if col >= self.cols || row >= self.vis_rows {
            return None;
        }
        let i = (top_row + row) * self.cols + col;
        (i < len).then_some(i)
    }

    /// As setas da foto grande e a área entre elas.
    fn view(&self) -> (Box4, Box4, Box4) {
        const ARROW: f32 = 56.0;
        let top = MARGIN + 6.0;
        let bottom = self.h - MARGIN - LEGEND_H;
        let y = (top + bottom) / 2.0 - ARROW / 2.0;
        let side = ARROW + 14.0;
        (
            (6.0, y, ARROW, ARROW),
            (kit::GLASS_W - 6.0 - ARROW, y, ARROW, ARROW),
            (side, top, kit::GLASS_W - 2.0 * side, bottom - top),
        )
    }
}

fn inside((x, y): (f32, f32), b: Box4) -> bool {
    x >= b.0 && y >= b.1 && x < b.0 + b.2 && y < b.1 + b.3
}

/// As setas do filtro por jogo, no canto do cabeçalho.
fn filter_arrows() -> (Box4, Box4) {
    let (y, right) = (MARGIN - 4.0, kit::GLASS_W - MARGIN);
    (
        (right - 300.0, y, 36.0, 28.0),
        (right - 36.0, y, 36.0, 28.0),
    )
}

type Art = (u32, u32, Vec<u8>);

/// Quem lê as fotos do disco, numa thread à parte.
struct Loader {
    tx: Sender<(u64, PathBuf)>,
    rx: Receiver<(u64, Option<Art>)>,
    asked: HashSet<u64>,
    failed: HashSet<u64>,
}

impl Loader {
    fn new() -> Self {
        let (tx, jobs) = mpsc::channel::<(u64, PathBuf)>();
        let (done, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("album-art".into())
            .spawn(move || {
                for (id, path) in jobs {
                    let img = shelf::decode_art_scaled(&path, 1024).ok();
                    if done.send((id, img)).is_err() {
                        break;
                    }
                }
            });
        Self {
            tx,
            rx,
            asked: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    /// Pede as fotos que faltam; com muitas na memória, solta as que não
    /// estão em `want`.
    fn want(&mut self, cab: &mut Cabinet, want: &[&Print]) {
        if self.asked.len() > KEEP {
            let keep: HashSet<u64> = want.iter().map(|p| print_id(p)).collect();
            self.asked.retain(|&id| {
                // Uma pedida que ainda não chegou fica: chegaria depois.
                let stay = keep.contains(&id) || !cab.has_image(id);
                if !stay {
                    cab.remove_image(id);
                }
                stay
            });
        }
        for p in want {
            let id = print_id(p);
            if self.asked.insert(id) {
                let _ = self.tx.send((id, p.path.clone()));
            }
        }
    }

    fn drain(&mut self, cab: &mut Cabinet) {
        for (id, img) in self.rx.try_iter().take(UPLOADS_PER_FRAME) {
            match img {
                Some((w, h, rgba)) => cab.set_image(id, w, h, &rgba),
                None => {
                    self.failed.insert(id);
                }
            }
        }
    }

    /// Espera todas as pedidas (fotos headless).
    fn wait(&mut self, cab: &mut Cabinet) {
        let limit = Instant::now() + Duration::from_secs(10);
        while Instant::now() < limit {
            self.drain(cab);
            let ready = |id: &u64| cab.has_image(*id) || self.failed.contains(id);
            if self.asked.iter().all(ready) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Solta as texturas ao sair do álbum.
    fn clear(&self, cab: &mut Cabinet) {
        for &id in &self.asked {
            cab.remove_image(id);
        }
    }
}

/// Um papel de polaroide com a foto, o nome dado a ela e, em letra miúda, o
/// jogo. `big` é a foto aberta, com a data e a posição na lista.
fn draw_polaroid(p: &mut Pen, b: Box4, print: &Print, failed: bool, big: Option<&str>, lit: bool) {
    let (x, y, w, h) = b;
    p.shadow(b, 1.0, 7.0, 4.0, 20);
    if lit {
        p.rr((x - 3.0, y - 3.0, w + 6.0, h + 6.0), 2.0, HILITE);
    }
    p.rr(b, 1.0, PAPER);
    let strip = if big.is_some() { 60.0 } else { STRIP_H };
    let photo = (x + BORDER, y + BORDER, w - BORDER * 2.0, h - BORDER - strip);
    p.rr(photo, 0.0, PHOTO_BG);
    if p.image(print_id(print), photo).is_none() {
        let st = Ui::new(14.0, (120, 120, 130));
        let at = (photo.0 + photo.2 / 2.0, photo.1 + photo.3 / 2.0);
        p.center(at.0, at.1, st, if failed { "?" } else { "…" });
    }
    let (sx, sw) = (x + BORDER + 2.0, w - BORDER * 2.0 - 4.0);
    let sy = photo.1 + photo.3;
    let (hand, meta, name_y, meta_y) = if big.is_some() {
        (20.0, 13.0, sy + 20.0, sy + 43.0)
    } else {
        (13.0, 11.0, sy + 13.0, sy + 29.0)
    };
    let st = Ui::new(hand, HAND).italic();
    let name = p.ellipsize(st, &print.caption, sw);
    p.mid(sx, name_y, st, &name);
    let st = Ui::new(meta, PRINTED);
    let mut room = sw;
    let mut line = print.game.clone();
    if let Some(pos) = big {
        line = format!("{line}, {}", format_date(print.mtime));
        room -= p.right(sx + sw, meta_y, st, pos) + 12.0;
    }
    let line = p.ellipsize(st, &line, room);
    // Sem nome, o jogo fica no meio da faixa.
    let meta_y = if print.caption.is_empty() && big.is_none() {
        sy + strip / 2.0
    } else {
        meta_y
    };
    p.mid(sx, meta_y, st, &line);
}

fn draw_header(p: &mut Pen, st: &AlbumState) {
    let mid = MARGIN + 10.0;
    p.mid(
        MARGIN,
        mid,
        Ui::new(26.0, kit::INK).bold(),
        tr!("screenshot album", "álbum de prints"),
    );
    if st.prints.is_empty() {
        return;
    }
    let (prev, next) = filter_arrows();
    for (b, sign) in [(prev, "‹"), (next, "›")] {
        let at = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
        p.center(at.0, at.1, Ui::new(20.0, kit::BLUE_TEXT), sign);
    }
    let from = prev.0 + prev.2;
    let cx = (from + next.0) / 2.0;
    let name = Ui::new(14.0, TEXT).semi();
    let label = p.ellipsize(name, st.filter_label(), next.0 - from - 8.0);
    p.center(cx, mid - 8.0, name, &label);
    let count = match st.visible().len() {
        1 => tr!("1 screenshot", "1 print").to_string(),
        n => tr!(format!("{n} screenshots"), format!("{n} prints")),
    };
    p.center(cx, mid + 10.0, Ui::new(12.0, DIM), &count);
}

fn draw_empty(p: &mut Pen, h: f32) {
    let (cx, y) = (kit::GLASS_W / 2.0, h / 2.0 - 100.0);
    // Uma polaroide vazia de enfeite.
    let b = (cx - 55.0, y, 110.0, 104.0);
    p.shadow(b, 1.0, 7.0, 4.0, 20);
    p.rr(b, 1.0, PAPER);
    p.rr((b.0 + 7.0, b.1 + 7.0, 96.0, 72.0), 0.0, PHOTO_BG);
    let st = Ui::new(17.0, TEXT);
    p.center(
        cx,
        y + 140.0,
        st,
        tr!("No screenshots yet", "Nenhum print ainda"),
    );
    let st = Ui::new(14.0, DIM);
    let tip = tr!(
        "While playing, the Shot button on the panel saves the screen here",
        "Durante o jogo, o botão Print do painel guarda a tela aqui"
    );
    p.center(cx, y + 166.0, st, tip);
}

fn draw_grid(p: &mut Pen, st: &AlbumState, lay: &Layout, failed: &HashSet<u64>) {
    let vis = st.visible();
    let first = st.top_row * lay.cols;
    let shown = vis.iter().enumerate().skip(first);
    for (n, &i) in shown.take(lay.cols * lay.vis_rows) {
        let b = lay.polaroid((n - first) / lay.cols, (n - first) % lay.cols);
        let print = &st.prints[i];
        let bad = failed.contains(&print_id(print));
        draw_polaroid(p, b, print, bad, None, n == st.cursor);
    }
    let rows = vis.len().div_ceil(lay.cols);
    if rows > lay.vis_rows {
        let track = lay.vis_rows as f32 * lay.cell_h;
        let part = track * lay.vis_rows as f32 / rows as f32;
        let at = (track - part) * st.top_row as f32 / (rows - lay.vis_rows) as f32;
        p.rr((kit::GLASS_W - 16.0, lay.y0 + at, 4.0, part), 2.0, STITCH);
    }
}

fn draw_view(p: &mut Pen, st: &AlbumState, lay: &Layout, failed: &HashSet<u64>) {
    let vis = st.visible();
    let Some(&i) = vis.get(st.cursor) else {
        return;
    };
    let print = &st.prints[i];
    let (left, right, area) = lay.view();
    let (iw, ih) = p.image_size(print_id(print)).unwrap_or((4.0, 3.0));
    let (pad_w, pad_h) = (BORDER * 2.0, BORDER + 60.0);
    let s = ((area.2 - pad_w) / iw).min((area.3 - pad_h) / ih);
    let (w, h) = (iw * s + pad_w, ih * s + pad_h);
    let b = (
        area.0 + (area.2 - w) / 2.0,
        area.1 + (area.3 - h) / 2.0,
        w,
        h,
    );
    let pos = format!("{} / {}", st.cursor + 1, vis.len());
    let bad = failed.contains(&print_id(print));
    draw_polaroid(p, b, print, bad, Some(&pos), false);
    if vis.len() > 1 {
        for (b, sign) in [(left, "‹"), (right, "›")] {
            p.border(b, 10.0, 1.0, STITCH, (60, 46, 38));
            let at = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
            p.center(at.0, at.1, Ui::new(26.0, kit::BLUE_TEXT), sign);
        }
    }
}

fn render(d: &mut Screen, st: &AlbumState, lay: &Layout, failed: &HashSet<u64>) {
    let mut p = d.pen(kit::GLASS_W);
    let p = &mut p;
    let page = (8.0, 8.0, kit::GLASS_W - 16.0, lay.h - 16.0);
    p.border(page, 4.0, 1.0, STITCH, LEATHER);
    let hints: &[(&[&str], &str)] = if st.prints.is_empty() {
        draw_header(p, st);
        draw_empty(p, lay.h);
        &[(&["B"], tr!("back", "voltar"))]
    } else if st.viewing {
        draw_view(p, st, lay, failed);
        &[
            (&["↔"], tr!("another shot", "outro print")),
            (&["B"], tr!("back", "voltar")),
        ]
    } else {
        draw_header(p, st);
        draw_grid(p, st, lay, failed);
        &[
            (&["↕"], tr!("row", "fileira")),
            (&["↔"], tr!("shot", "print")),
            (&["A"], tr!("open", "abrir")),
            (&["L1 R1"], tr!("game", "jogo")),
            (&["B"], tr!("back", "voltar")),
        ]
    };
    let left = (kit::GLASS_W - p.hints_w(hints)) / 2.0;
    p.hints(left, lay.h - MARGIN - 2.0, hints);
}

/// O que a tela mostra agora: a foto sob o cursor primeiro, depois as que
/// estão à vista (na grade) ou as vizinhas (na foto grande).
fn wanted<'a>(st: &'a AlbumState, lay: &Layout) -> Vec<&'a Print> {
    let vis = st.visible();
    if vis.is_empty() {
        return Vec::new();
    }
    let mut want = vec![vis[st.cursor]];
    if st.viewing {
        want.push(vis[(st.cursor + 1) % vis.len()]);
        want.push(vis[(st.cursor + vis.len() - 1) % vis.len()]);
    } else {
        let shown = vis.iter().skip(st.top_row * lay.cols);
        want.extend(shown.take(lay.cols * lay.vis_rows));
    }
    want.into_iter().map(|i| &st.prints[i]).collect()
}

/// O álbum interativo. `Pick::Back` volta à estante.
pub fn run(plat: &mut Platform, cab: &mut Cabinet, notes_dir: &Path) -> Result<Pick> {
    let mut loader = Loader::new();
    let pick = run_loop(plat, cab, notes_dir, &mut loader);
    loader.clear(cab);
    Ok(pick)
}

fn run_loop(plat: &mut Platform, cab: &mut Cabinet, notes_dir: &Path, loader: &mut Loader) -> Pick {
    let mut st = AlbumState::new(list_prints(notes_dir));
    cab.set_shelf_panel(shelf::empty_shelf_panel());
    let frame = crate::runner::UI_FRAME;
    let mut next = Instant::now();
    loop {
        let lay = layout(shelf::glass_height(cab));
        let m = plat.poll_menu(MenuMode::Nav);
        if m.quit {
            return Pick::Quit;
        }
        let cols = lay.cols;
        for nav in &m.nav {
            if st.viewing {
                match nav {
                    MenuNav::Left | MenuNav::PageUp => st.step_view(-1),
                    MenuNav::Right | MenuNav::PageDown => st.step_view(1),
                    MenuNav::Back => st.viewing = false,
                    _ => {}
                }
                continue;
            }
            match nav {
                MenuNav::Back => return Pick::Back,
                MenuNav::Start => return Pick::Settings,
                MenuNav::Left => st.move_cursor(-1, 0, cols),
                MenuNav::Right => st.move_cursor(1, 0, cols),
                MenuNav::Up => st.move_cursor(0, -1, cols),
                MenuNav::Down => st.move_cursor(0, 1, cols),
                MenuNav::Home => st.home_end(false),
                MenuNav::End => st.home_end(true),
                MenuNav::PageUp => st.cycle_filter(-1),
                MenuNav::PageDown | MenuNav::Y => st.cycle_filter(1),
                MenuNav::Confirm => st.viewing = st.current().is_some(),
                _ => {}
            }
        }
        if let Some((x, y)) = m.click {
            let (ox, oy) = cab.window_to_output(x, y);
            cab.try_tv_click(ox, oy);
            if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                return Pick::Quit;
            }
            match cab.hit_shelf_button(ox, oy) {
                Some(ShelfButton::Back) if st.viewing => st.viewing = false,
                Some(ShelfButton::Back) => return Pick::Back,
                Some(ShelfButton::Settings) => return Pick::Settings,
                Some(ShelfButton::Refresh) => return Pick::Refresh,
                Some(_) => {}
                None => {
                    if let Some((_, at)) = shelf::glass_point(cab, (x, y)) {
                        click(&mut st, &lay, at);
                    }
                }
            }
        }
        st.scroll_to_cursor(lay.cols, lay.vis_rows);
        loader.want(cab, &wanted(&st, &lay));
        loader.drain(cab);
        let failed = &loader.failed;
        cab.frame_shelf(LEATHER, |d: &mut Screen| render(d, &st, &lay, failed));
        crate::runner::pace_ui(&mut next, frame, plat, cab);
    }
}

/// Um clique na grade ou na foto grande.
fn click(st: &mut AlbumState, lay: &Layout, at: (f32, f32)) {
    if st.prints.is_empty() {
        return;
    }
    if st.viewing {
        let (left, right, area) = lay.view();
        if inside(at, left) {
            st.step_view(-1);
        } else if inside(at, right) {
            st.step_view(1);
        } else if !inside(at, area) {
            st.viewing = false;
        }
        return;
    }
    let (prev, next) = filter_arrows();
    if inside(at, prev) {
        st.cycle_filter(-1);
    } else if inside(at, next) {
        st.cycle_filter(1);
    } else if let Some(i) = lay.cell_at(at, st.top_row, st.visible().len()) {
        st.cursor = i;
        st.viewing = true;
    }
}

/// Uma foto do álbum sem janela interativa: a grade, ou o primeiro print
/// aberto com `view`.
pub fn capture_preview(cab: &mut Cabinet, notes_dir: &Path, view: bool, path: &Path) -> Result<()> {
    let mut st = AlbumState::new(list_prints(notes_dir));
    st.viewing = view && st.current().is_some();
    cab.set_shelf_panel(shelf::empty_shelf_panel());
    let lay = layout(shelf::glass_height(cab));
    let mut loader = Loader::new();
    loader.want(cab, &wanted(&st, &lay));
    loader.wait(cab);
    let failed = &loader.failed;
    cab.capture_shelf(LEATHER, |d: &mut Screen| render(d, &st, &lay, failed), path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
    loader.clear(cab);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(game: &str, slot: u8, mtime: u64) -> Print {
        Print {
            game: game.into(),
            slot,
            path: PathBuf::from(format!("{game}/{slot:02}.png")),
            caption: String::new(),
            mtime,
        }
    }

    fn sample() -> AlbumState {
        AlbumState::new(vec![
            pr("Tomate", 1, 50),
            pr("Milho", 2, 40),
            pr("Tomate", 2, 30),
            pr("Milho", 1, 20),
            pr("Rúcula", 1, 10),
        ])
    }

    #[test]
    fn slot_file_names_parse_strictly() {
        assert_eq!(parse_slot_file("01.png"), Some(1));
        assert_eq!(parse_slot_file("15.png"), Some(15));
        assert_eq!(parse_slot_file("00.png"), None);
        assert_eq!(parse_slot_file("16.png"), None);
        assert_eq!(parse_slot_file("1.png"), None);
        assert_eq!(parse_slot_file("01.txt"), None);
        assert_eq!(parse_slot_file("slots.json"), None);
    }

    #[test]
    fn captions_are_read_and_bad_json_is_tolerated() {
        let c = parse_captions(
            r#"{"slots":{"3":{"pinned":true,"label":" chefe final "},"4":{"label":""}},"text_slots":{"1":{"label":"x"}}}"#,
        );
        assert_eq!(c.len(), 1);
        assert_eq!(c[&3], "chefe final");
        assert!(parse_captions("not json").is_empty());
    }

    #[test]
    fn games_are_unique_and_sorted() {
        assert_eq!(games_of(&sample().prints), ["Milho", "Rúcula", "Tomate"]);
    }

    #[test]
    fn filter_cycles_through_all_and_each_game() {
        let mut s = sample();
        assert_eq!(s.visible().len(), 5);
        s.cursor = 3;
        s.cycle_filter(1);
        assert_eq!(s.filter, Some(0));
        assert_eq!(s.cursor, 0);
        assert_eq!(s.visible(), [1, 3]); // Milho
        s.cycle_filter(1);
        s.cycle_filter(1);
        assert_eq!(s.visible(), [0, 2]); // Tomate
        s.cycle_filter(1);
        assert_eq!(s.filter, None);
        s.cycle_filter(-1);
        assert_eq!(s.filter, Some(2));
    }

    #[test]
    fn cursor_moves_and_clamps() {
        let mut s = sample();
        s.move_cursor(-1, 0, 3);
        assert_eq!(s.cursor, 0);
        s.move_cursor(1, 0, 3);
        assert_eq!(s.cursor, 1);
        s.move_cursor(0, 1, 3); // 1 + 3 = 4
        assert_eq!(s.cursor, 4);
        s.move_cursor(0, 1, 3); // passou do fim: o último
        assert_eq!(s.cursor, 4);
        s.move_cursor(0, -1, 3);
        assert_eq!(s.cursor, 1);
        s.move_cursor(0, -1, 3);
        assert_eq!(s.cursor, 0);
        s.home_end(true);
        assert_eq!(s.cursor, 4);
        s.home_end(false);
        assert_eq!(s.cursor, 0);
    }

    #[test]
    fn two_row_jumps_and_scrolling_follow_the_cursor() {
        let mut s = AlbumState::new((0..20).map(|i| pr("G", 1, i)).collect());
        s.move_cursor(0, 2, 4); // duas fileiras de quatro
        assert_eq!(s.cursor, 8);
        s.scroll_to_cursor(4, 2);
        assert_eq!(s.top_row, 1); // a fileira 2 à vista
        s.move_cursor(0, -2, 4);
        s.scroll_to_cursor(4, 2);
        assert_eq!((s.cursor, s.top_row), (0, 0));
    }

    #[test]
    fn big_view_steps_and_wraps() {
        let mut s = sample();
        s.step_view(-1);
        assert_eq!(s.cursor, 4);
        s.step_view(1);
        assert_eq!(s.cursor, 0);
        let mut empty = AlbumState::new(vec![]);
        empty.step_view(1);
        empty.move_cursor(1, 1, 3);
        assert_eq!(empty.cursor, 0);
        assert_eq!(empty.current(), None);
    }

    #[test]
    fn the_grid_fits_and_finds_the_print_under_a_point() {
        for h in [580.0, 634.0, 700.0] {
            let lay = layout(h);
            assert!(lay.vis_rows >= 2);
            let (x, y, w, ph) = lay.polaroid(lay.vis_rows - 1, lay.cols - 1);
            assert!(x + w <= kit::GLASS_W && y + ph <= h - MARGIN - 12.0);
            let (x, y, ..) = lay.polaroid(0, 1);
            let at = (x + 3.0, y + 3.0);
            assert_eq!(lay.cell_at(at, 0, 10), Some(1));
            assert_eq!(lay.cell_at(at, 2, 20), Some(2 * lay.cols + 1));
            assert_eq!(lay.cell_at(at, 0, 1), None);
            assert_eq!(lay.cell_at((x, 0.0), 0, 10), None);
        }
    }

    #[test]
    fn clicks_open_close_and_step() {
        let mut s = sample();
        let lay = layout(634.0);
        let on = |b: Box4| (b.0 + 5.0, b.1 + 5.0);
        click(&mut s, &lay, on(lay.polaroid(0, 1)));
        assert!(s.viewing);
        assert_eq!(s.cursor, 1);
        let (left, right, _) = lay.view();
        click(&mut s, &lay, on(right));
        assert_eq!(s.cursor, 2);
        click(&mut s, &lay, on(left));
        assert_eq!(s.cursor, 1);
        click(&mut s, &lay, (1.0, 633.0)); // fora da foto
        assert!(!s.viewing);
        click(&mut s, &lay, on(filter_arrows().1));
        assert_eq!(s.filter, Some(0));
    }

    #[test]
    fn dates_are_civil() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        assert_eq!(civil_date(1_000_000_000), (2001, 9, 9));
        assert_eq!(civil_date(1_709_164_800), (2024, 2, 29));
    }

    #[test]
    fn scan_reads_games_slots_captions_newest_first() {
        let dir = std::env::temp_dir().join(format!("album-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Milho")).unwrap();
        std::fs::create_dir_all(dir.join("Tomate")).unwrap();
        std::fs::write(dir.join("Milho/03.png"), b"x").unwrap();
        std::fs::write(dir.join("Milho/notas.txt"), b"x").unwrap();
        std::fs::write(
            dir.join("Milho/slots.json"),
            r#"{"slots":{"3":{"label":"castelo"}}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("Tomate/01.png"), b"x").unwrap();
        std::fs::write(dir.join("loose.png"), b"x").unwrap();
        let got = list_prints(&dir);
        assert_eq!(got.len(), 2);
        let mario = got.iter().find(|p| p.game == "Milho").unwrap();
        assert_eq!((mario.slot, mario.caption.as_str()), (3, "castelo"));
        assert!(got
            .iter()
            .find(|p| p.game == "Tomate")
            .unwrap()
            .caption
            .is_empty());
        assert!(list_prints(&dir.join("nope")).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
