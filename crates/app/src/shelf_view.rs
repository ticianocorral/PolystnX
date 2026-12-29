//! A estante no vidro da TV: onde cada coisa fica e como é desenhada. As
//! medidas são as do SixteeN (vidro com 846 de largura) e servem igual ao
//! desenho e ao clique: o cabeçalho, a faixa de favoritos (chapada, sem
//! móvel) e, embaixo, a grade de capas dentro do móvel.

use polystnx_platform::kit::{self, Box4, Pen};
use polystnx_platform::{tr, Rect, Screen, Ui};

use crate::config::ShelfTheme;
use crate::shelf::draw_generic_cd;

const GAP: i32 = 18;
pub const MARGIN: i32 = 28;
const HEADER_H: i32 = 54;
/// Respiro entre as capas das pontas e os montantes do móvel.
const SHELF_INSET: i32 = 14;
/// A legenda dos botões mora embaixo da grade.
const LEGEND_H: i32 = 54;
const SCROLLBAR_W: i32 = 6;
const SCROLLBAR_RESERVE: i32 = 16;
const STRIP_W: i32 = 160;
const STRIP_H: i32 = 120;
const STRIP_STEP: i32 = STRIP_W + 14;
const FAV_LABEL_H: i32 = 24;
const ALL_LABEL_H: i32 = 36;
/// Quantos favoritos aparecem de uma vez.
pub const STRIP_VIS: usize = 4;

/// A margem e o meio vertical do cabeçalho.
const HEAD_PAD: f32 = 48.0;
const HEAD_MID: f32 = 47.0;
const SEARCH: Box4 = (578.0, HEAD_MID - 17.0, 220.0, 34.0);

const SUBTITLE: kit::Rgb = kit::hex(0x9a948b);

/// As duas partes da estante, de cima para baixo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Fav,
    All,
}

/// A grade de capas dentro do móvel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    pub x0: i32,
    pub y0: i32,
    /// O passo de uma capa para a outra, com o vão.
    pub cell_w: i32,
    pub cell_h: i32,
    pub item_w: i32,
    pub item_h: i32,
    pub cols: usize,
    pub vis_rows: usize,
}

impl Grid {
    /// Quatro colunas e três fileiras, que dividem a altura de `top` até a
    /// legenda.
    fn new(h: i32, top: i32) -> Self {
        let (cols, rows) = (4, 3);
        let room_w = kit::GLASS_W as i32 - MARGIN * 2 - SCROLLBAR_RESERVE - SHELF_INSET * 2;
        let avail = h - top - LEGEND_H;
        let by_width = (room_w - GAP * (cols - 1)) / cols;
        let item_h = ((avail + GAP) / rows - GAP).max(36);
        let item_w = (item_h * 4 / 3).min(by_width);
        let (cell_w, cell_h) = (item_w + GAP, item_h + GAP);
        Self {
            x0: MARGIN + SHELF_INSET + (room_w - (cols * cell_w - GAP)) / 2,
            y0: top,
            cell_w,
            cell_h,
            item_w,
            item_h,
            cols: cols as usize,
            vis_rows: rows as usize,
        }
    }
}

/// A estante inteira numa certa rolagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    h: i32,
    pub grid: Grid,
    /// Quantos favoritos há (nenhum = a faixa some) e o primeiro à vista.
    fav: usize,
    fav_first: usize,
    all: usize,
    /// A primeira fileira da grade à vista.
    top: usize,
}

impl Layout {
    /// `h` é a altura do vidro nas medidas do desenho.
    pub fn new(h: f32, fav: usize, all: usize) -> Self {
        let mut top = MARGIN + HEADER_H;
        if fav > 0 {
            top += FAV_LABEL_H + STRIP_H + GAP + ALL_LABEL_H;
        }
        Self {
            h: h as i32,
            grid: Grid::new(h as i32, top),
            fav,
            fav_first: 0,
            all,
            top: 0,
        }
    }

    /// A mesma estante rolada: o primeiro favorito e a primeira fileira.
    pub fn scrolled(mut self, fav_first: usize, top: usize) -> Self {
        self.fav_first = fav_first;
        self.top = top;
        self
    }

    /// O tamanho do vidro nas medidas do desenho.
    pub fn size(&self) -> (u32, u32) {
        (kit::GLASS_W as u32, self.h as u32)
    }

    pub fn rows(&self) -> usize {
        self.all.div_ceil(self.grid.cols)
    }

    /// Os jogos de uma parte que estão à vista.
    pub fn visible(&self, zone: Zone) -> std::ops::Range<usize> {
        match zone {
            Zone::Fav => self.fav_first..(self.fav_first + STRIP_VIS).min(self.fav),
            Zone::All => {
                let start = (self.top * self.grid.cols).min(self.all);
                start..(start + self.grid.vis_rows * self.grid.cols).min(self.all)
            }
        }
    }

    /// Onde fica o jogo `i` (que tem de estar à vista) de uma parte.
    fn slot(&self, zone: Zone, i: usize) -> Box4 {
        let (x, y, w, h) = match zone {
            Zone::Fav => (
                MARGIN + (i - self.fav_first) as i32 * STRIP_STEP,
                MARGIN + HEADER_H + FAV_LABEL_H,
                STRIP_W,
                STRIP_H,
            ),
            Zone::All => {
                let g = &self.grid;
                let row = (i / g.cols - self.top) as i32;
                let col = (i % g.cols) as i32;
                let at = (g.x0 + col * g.cell_w, g.y0 + row * g.cell_h);
                // A capa não encosta na prateleira de cima (nem na travessa).
                let air = g.item_h / 10;
                (at.0, at.1 + air, g.item_w, g.item_h - air)
            }
        };
        (x as f32, y as f32, w as f32, h as f32)
    }

    /// O jogo sob um ponto do vidro (medidas do desenho).
    pub fn hit(&self, at: (f32, f32)) -> Option<(Zone, usize)> {
        [Zone::Fav, Zone::All].into_iter().find_map(|zone| {
            self.visible(zone)
                .find(|&i| inside(self.slot(zone, i), at))
                .map(|i| (zone, i))
        })
    }

    fn arrows(&self) -> Option<[Box4; 2]> {
        let y = (MARGIN + HEADER_H + 1) as f32;
        let right = kit::GLASS_W - MARGIN as f32 - 36.0;
        (self.fav > STRIP_VIS).then_some([(right - 44.0, y, 36.0, 22.0), (right, y, 36.0, 22.0)])
    }
}

pub fn inside(b: Box4, (x, y): (f32, f32)) -> bool {
    x >= b.0 && y >= b.1 && x < b.0 + b.2 && y < b.1 + b.3
}

/// O que há no alto da estante, da esquerda para a direita.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// A "sugestão da noite", se ligada nas configurações.
    Night,
    Album,
    Refresh,
    History,
    Search,
    /// As setas da faixa de favoritos; `true` = para a direita.
    Arrow(bool),
}

/// Os botões do cabeçalho, na ordem em que o controle passeia por eles.
pub fn tools(night: bool) -> &'static [Tool] {
    const TOOLS: [Tool; 5] = [
        Tool::Night,
        Tool::Album,
        Tool::Refresh,
        Tool::History,
        Tool::Search,
    ];
    &TOOLS[usize::from(!night)..]
}

fn tool_box(tool: Tool) -> Box4 {
    let y = HEAD_MID - 14.0;
    match tool {
        Tool::Night => (264.0, y, 80.0, 28.0),
        Tool::Album => (346.0, y, 62.0, 28.0),
        Tool::Refresh => (410.0, y, 74.0, 28.0),
        Tool::History => (486.0, y, 71.0, 28.0),
        _ => SEARCH,
    }
}

/// O botão do alto (ou a seta dos favoritos) sob um ponto do vidro.
pub fn tool_at(layout: &Layout, at: (f32, f32), night: bool) -> Option<Tool> {
    let mut tools = tools(night).iter().copied();
    let tool = tools.find(|&t| inside(tool_box(t), at));
    tool.or_else(|| {
        let [left, right] = layout.arrows()?;
        if inside(left, at) {
            Some(Tool::Arrow(false))
        } else {
            inside(right, at).then_some(Tool::Arrow(true))
        }
    })
}

/// O cabeçalho: quantos jogos, os botões e a busca. `typing` é o texto em
/// digitação; `focus`, o botão sob o controle.
pub fn draw_header(
    p: &mut Pen,
    layout: &Layout,
    count: &str,
    query: &str,
    typing: Option<&str>,
    focus: Option<Tool>,
    night: bool,
) {
    let sub = Ui::new(12.0, SUBTITLE);
    let top = HEAD_MID - (28.0 + sub.line_h()) / 2.0;
    p.mid(HEAD_PAD, top + 12.0, Ui::new(24.0, kit::INK).bold(), count);
    if layout.fav == 0 {
        p.text(
            HEAD_PAD,
            top + 28.0,
            sub,
            tr!("all games", "todos os jogos"),
        );
    } else {
        let x = MARGIN as f32;
        p.text(
            x,
            (MARGIN + HEADER_H) as f32 + 2.0,
            sub,
            tr!("favorites", "favoritos"),
        );
        p.text(
            x,
            (layout.grid.y0 - ALL_LABEL_H) as f32 + 8.0,
            sub,
            tr!("all games", "todos os jogos"),
        );
    }

    let white = (255, 255, 255);
    let left = if night { 261.0 } else { 343.0 };
    let rail = (left, HEAD_MID - 17.0, 560.0 - left, 34.0);
    p.rra(rail, 9.0, white, 15);
    let st = Ui::new(13.0, kit::hex(0xd8d2c8));
    for (tool, name) in [
        (Tool::Night, tr!("tonight", "sugestão")),
        (Tool::Album, tr!("album", "álbum")),
        (Tool::Refresh, tr!("refresh", "atualizar")),
        (Tool::History, tr!("history", "histórico")),
    ] {
        if tool == Tool::Night && !night {
            continue;
        }
        let b = tool_box(tool);
        p.center(b.0 + b.2 / 2.0, HEAD_MID, st, name);
    }
    if let Some([left, right]) = layout.arrows() {
        let more = layout.visible(Zone::Fav).end < layout.fav;
        for (b, glyph, on) in [(left, "<", layout.fav_first > 0), (right, ">", more)] {
            let c = if on { st.color } else { kit::OFF };
            p.center(
                b.0 + b.2 / 2.0,
                b.1 + b.3 / 2.0,
                Ui { color: c, ..st },
                glyph,
            );
        }
    }

    p.rra(SEARCH, 9.0, white, 20);
    if typing.is_some() {
        p.rule(SEARCH.0 + 6.0, SEARCH.1, SEARCH.2 - 12.0, kit::BLUE_TEXT);
    }
    let grey = kit::hex(0x8f897f);
    let ring: Vec<(f32, f32)> = (0..=20)
        .map(|i| {
            let a = i as f32 / 20.0 * std::f32::consts::TAU;
            let (cx, cy) = (SEARCH.0 + 18.9, HEAD_MID - 0.6);
            (cx + 4.1 * a.cos(), cy + 4.1 * a.sin())
        })
        .collect();
    let handle = vec![
        (SEARCH.0 + 22.0, HEAD_MID + 2.5),
        (SEARCH.0 + 24.5, HEAD_MID + 5.0),
    ];
    p.stroke(&[ring, handle], 1.3, grey);
    let (x, room) = (SEARCH.0 + 35.0, SEARCH.2 - 47.0);
    let ink = Ui::new(13.0, kit::INK);
    match typing {
        // Digitando, o fim do texto fica sempre à vista.
        Some(draft) => {
            let mut shown = format!("{draft}_");
            while p.measure(ink, &shown) > room {
                shown.remove(0);
            }
            p.mid(x, HEAD_MID, ink, &shown);
        }
        None if query.is_empty() => {
            p.mid(x, HEAD_MID, Ui::new(13.0, grey), tr!("search…", "buscar…"));
        }
        None => {
            let shown = p.ellipsize(ink, query, room);
            p.mid(x, HEAD_MID, ink, &shown);
        }
    }
    if let Some(tool) = focus {
        outline(p, tool_box(tool), 3.0, kit::BLUE, 255);
    }
}

/// Uma moldura de 2 em volta da caixa, a `pad` dela.
fn outline(p: &mut Pen, b: Box4, pad: f32, c: kit::Rgb, a: u8) {
    let (x, y) = (b.0 - pad, b.1 - pad);
    let (w, h) = (b.2 + 2.0 * pad, b.3 + 2.0 * pad);
    for side in [
        (x, y, w, 2.0),
        (x, y + h - 2.0, w, 2.0),
        (x, y + 2.0, 2.0, h - 4.0),
        (x + w - 2.0, y + 2.0, 2.0, h - 4.0),
    ] {
        p.rra(side, 0.0, c, a);
    }
}

/// Uma capa da estante.
pub struct Cover<'a> {
    pub id: u64,
    pub title: &'a str,
    pub year: Option<&'a str>,
    pub selected: bool,
    pub hovered: bool,
    pub favorite: bool,
}

/// O jogo `i` de uma parte, em pé no lugar dele. Dentro do móvel a capa
/// ganha a sombra no fundo e o suporte do tema, e fica um tom abaixo quando
/// não é a escolhida; os favoritos ficam fora dele.
pub fn draw_cover(
    d: &mut Screen,
    layout: &Layout,
    (zone, i): (Zone, usize),
    c: &Cover,
    theme: ShelfTheme,
) {
    const BLACK: kit::Rgb = (0, 0, 0);
    const WOOD_SHADE: kit::Rgb = (10, 6, 4);
    /// A luz quente da vitrine, que marca a escolhida.
    const GLOW: kit::Rgb = (246, 236, 214);
    let (x, y, w, h) = layout.slot(zone, i);
    let shelved = zone == Zone::All;
    let base = y + h;
    let lift = if c.selected { 6.0 } else { 0.0 };
    let slot = (x + 2.0, y - lift, w - 4.0, h - 4.0);
    let light = if shelved && !c.selected { 0.73 } else { 1.0 };

    let mut p = d.pen(kit::GLASS_W);
    let art = p.standing(c.id, slot);
    // Sem arte: o disco gravado, com o nome escrito à mão.
    let b = art.unwrap_or_else(|| {
        let s = slot.2.min(slot.3);
        (slot.0 + (slot.2 - s) / 2.0, slot.1 + slot.3 - s, s, s)
    });
    let (cx, cy, cw, ch) = b;
    if shelved {
        for (off, a) in [(9.0, 40), (6.0, 60), (3.0, 70)] {
            p.rra((cx + off, cy - off / 2.0, cw, ch - 4.0), 0.0, BLACK, a);
        }
    }
    let a = if c.selected { 70 } else { 120 };
    p.rra((cx + 2.0, base, cw - 4.0, 3.0), 0.0, WOOD_SHADE, a);
    p.rra(
        (cx - 2.0, base + 3.0, cw + 6.0, 2.0),
        0.0,
        WOOD_SHADE,
        a / 2,
    );

    if art.is_some() {
        p.image_standing(c.id, b, light);
        if !d.image_vazado(c.id) {
            // Capa chapada: vira caixa, com lateral e quinas de luz.
            let mut p = d.pen(kit::GLASS_W);
            let white = (255, 255, 255);
            p.rra((cx + cw, cy + 3.0, 4.0, ch - 3.0), 0.0, (14, 12, 12), 230);
            p.rra((cx, cy, 1.0, ch), 0.0, white, 40);
            p.rra((cx, cy, cw, 1.0), 0.0, white, 50);
        }
    } else {
        let r = p.hit(b);
        let seed = (c.id ^ (c.id >> 32)) as u32;
        let px = (r.x(), r.y(), r.width(), r.height());
        draw_generic_cd(d, c.title, c.year, seed, px);
        if light < 1.0 {
            d.pen(kit::GLASS_W).rra(b, 0.0, BLACK, 70);
        }
    }

    let mut p = d.pen(kit::GLASS_W);
    if shelved {
        match theme {
            ShelfTheme::Wood | ShelfTheme::HiFi | ShelfTheme::Memphis | ShelfTheme::Ps1 => {
                stand(&mut p, b, base)
            }
            ShelfTheme::Metal | ShelfTheme::Arcade => wire_rail(&mut p, b, base),
        }
    }
    if c.selected {
        // O filete aceso no tampo e a luz colada na capa.
        p.rr((cx - 4.0, base + 1.0, cw + 8.0, 2.0), 0.0, GLOW);
        outline(&mut p, b, 4.0, GLOW, 40);
        outline(&mut p, b, 2.0, GLOW, 90);
        p.rra((cx, cy, cw, 2.0), 0.0, (255, 250, 240), 150);
    }
    if c.favorite {
        star(&mut p, cx + cw - 12.0, cy + 12.0, 8.0, (214, 40, 40));
    }
    if c.hovered {
        // O convite para jogar: um CD com a seta de play.
        let (x, y) = (cx + cw - 24.0, cy + ch - 24.0);
        p.disc(x, y, 17.0, (176, 182, 192));
        p.disc(x, y, 4.0, (24, 24, 28));
        let tip = (x + 10.0, y);
        let tri = [(x - 1.0, y - 6.0), tip, tip, (x - 1.0, y + 6.0)];
        p.quad(tri, (20, 20, 26), 255);
    }
}

/// O suporte de acrílico: a base no tampo e a aba que segura o pé da capa.
fn stand(p: &mut Pen, (cx, _, cw, ch): Box4, base: f32) {
    let w = (cw * 0.62).clamp(28.0, (cw - 8.0).max(28.0));
    let x = cx + (cw - w) / 2.0;
    let lip = (ch / 14.0).clamp(4.0, 9.0);
    p.rra(
        (x - 3.0, base - 1.0, w + 6.0, 4.0),
        0.0,
        (210, 222, 232),
        56,
    );
    p.rra(
        (x - 3.0, base + 2.0, w + 6.0, 1.0),
        0.0,
        (225, 235, 245),
        120,
    );
    p.rra((x, base - lip, w, lip), 0.0, (214, 226, 236), 70);
    p.rra((x, base - lip, w, 1.0), 0.0, (244, 248, 252), 200);
    for x in [x, x + w - 1.0] {
        p.rra((x, base - lip, 1.0, lip), 0.0, (240, 246, 252), 110);
    }
}

/// O arame cromado do expositor de metal, na frente do pé da capa.
fn wire_rail(p: &mut Pen, (cx, _, cw, ch): Box4, base: f32) {
    let lip = (ch / 12.0).clamp(5.0, 10.0);
    let y = base - lip;
    for x in [cx - 4.0, cx + cw + 2.0] {
        p.rr((x, y, 2.0, lip), 0.0, (150, 156, 164));
        p.rr((x, y, 1.0, lip), 0.0, (222, 228, 234));
    }
    p.rr((cx - 5.0, y, cw + 10.0, 2.0), 0.0, (168, 174, 182));
    p.rr((cx - 5.0, y, cw + 10.0, 1.0), 0.0, (238, 242, 246));
    p.rra((cx, y + 2.0, cw, 1.0), 0.0, (0, 0, 0), 90);
}

/// Uma estrela de cinco pontas.
fn star(p: &mut Pen, cx: f32, cy: f32, r: f32, c: kit::Rgb) {
    let at = |i: usize| {
        let a = (i as f32 * 36.0 - 90.0).to_radians();
        let r = if i.is_multiple_of(2) { r } else { r * 0.42 };
        (cx + r * a.cos(), cy + r * a.sin())
    };
    for i in 0..5 {
        p.quad([(cx, cy), at(2 * i + 9), at(2 * i), at(2 * i + 1)], c, 255);
    }
}

/// A barra que diz onde a grade está, quando não cabe inteira.
pub fn draw_scroll(p: &mut Pen, layout: &Layout) {
    let (g, rows) = (&layout.grid, layout.rows());
    if rows <= g.vis_rows {
        return;
    }
    let w = SCROLLBAR_W as f32;
    let (x, y) = (kit::GLASS_W - MARGIN as f32 - w, g.y0 as f32);
    let h = (g.vis_rows as i32 * g.cell_h - GAP) as f32;
    let part = (h * g.vis_rows as f32 / rows as f32).max(16.0);
    let at = (h - part) * layout.top as f32 / (rows - g.vis_rows) as f32;
    p.rr((x, y, w, h), 0.0, (48, 44, 42));
    p.rr((x, y + at, w, part), 0.0, (200, 194, 186));
}

/// O cartão da sugestão da noite: a caixa e os botões "jogar", "outra" e
/// "fechar", os mesmos para o desenho e para o clique.
pub struct NightBoxes {
    pub card: Box4,
    pub play: Box4,
    pub again: Box4,
    pub close: Box4,
}

pub fn night_boxes(h: f32) -> NightBoxes {
    let (x, y) = ((kit::GLASS_W - 620.0) / 2.0, ((h - 300.0) / 2.0).max(8.0));
    let button = |dx: f32, w: f32| (x + dx, y + 242.0, w, 36.0);
    NightBoxes {
        card: (x, y, 620.0, 300.0),
        play: button(220.0, 126.0),
        again: button(356.0, 126.0),
        close: button(492.0, 108.0),
    }
}

/// Desenha o cartão por cima da estante. `pick` é o jogo sorteado e a razão;
/// sem nenhum, só avisa e fecha.
pub fn draw_night(d: &mut Screen, pick: Option<(&Cover, &str)>) {
    let mut p = d.pen(kit::GLASS_W);
    let h = p.height();
    let b = night_boxes(h);
    let (x, y, w, _) = b.card;
    p.rra((0.0, 0.0, kit::GLASS_W, h), 0.0, (0, 0, 0), 175);
    p.border(b.card, 16.0, 1.0, kit::BTN_EDGE, kit::hex(0x171512));
    let title = tr!("tonight's pick", "sugestão da noite");
    p.caption(x + 24.0, y + 20.0, title);
    let button = |p: &mut Pen, b: Box4, key: &str, name: &str| {
        p.border(b, 9.0, 1.0, kit::BTN_EDGE, kit::TILE);
        let hint: [(&[&str], &str); 1] = [(&[key], name)];
        let w = p.hints_w(&hint);
        p.hints(b.0 + (b.2 - w) / 2.0, b.1 + b.3 / 2.0, &hint);
    };
    button(&mut p, b.close, "B", tr!("close", "fechar"));
    let Some((c, why)) = pick else {
        let msg = tr!(
            "no game with a ROM on the shelf yet",
            "nenhum jogo com ROM na estante ainda"
        );
        let st = Ui::new(16.0, kit::TEXT);
        p.center(x + w / 2.0, y + 130.0, st, msg);
        return;
    };
    button(&mut p, b.play, "A", tr!("play", "jogar"));
    button(&mut p, b.again, "X", tr!("another", "outra"));

    let slot = (x + 24.0, y + 52.0, 172.0, 226.0);
    match p.standing(c.id, slot) {
        Some(art) => {
            let up = (art.0, art.1 - (art.1 - slot.1) / 2.0, art.2, art.3);
            p.image_standing(c.id, up, 1.0);
        }
        None => {
            let r = p.hit((slot.0, slot.1 + 27.0, slot.2, slot.2));
            let seed = (c.id ^ (c.id >> 32)) as u32;
            let px = (r.x(), r.y(), r.width(), r.height());
            draw_generic_cd(d, c.title, c.year, seed, px);
        }
    }
    let mut p = d.pen(kit::GLASS_W);
    let tx = x + 220.0;
    let mut ty = y + 54.0;
    let st = Ui::new(22.0, kit::INK).bold();
    for line in p.wrap(st, c.title, 380.0).iter().take(3) {
        p.text(tx, ty, st, line);
        ty += 29.0;
    }
    if let Some(year) = c.year {
        p.text(tx, ty + 2.0, Ui::new(14.0, SUBTITLE), year);
        ty += 24.0;
    }
    p.text(tx, ty + 10.0, Ui::new(15.0, kit::BLUE_TEXT), why);
}

/// Uma fileira de dicas centrada no pé do vidro.
pub fn draw_hints(p: &mut Pen, mid: f32, items: &[(&[&str], &str)]) -> Vec<Rect> {
    let x = (kit::GLASS_W - p.hints_w(items)) / 2.0;
    p.hints(x, mid, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_by_three_always_fits_above_the_legend() {
        for h in [580.0, 634.0, 700.0] {
            for fav in [0, 3] {
                let l = Layout::new(h, fav, 40);
                let g = l.grid;
                assert_eq!((g.cols, g.vis_rows), (4, 3));
                let bottom = g.y0 + 3 * g.cell_h - GAP;
                assert!(bottom <= h as i32 - LEGEND_H, "{bottom}");
                assert!(g.x0 >= MARGIN + SHELF_INSET);
                assert!(g.x0 + 4 * g.cell_w - GAP <= kit::GLASS_W as i32 - MARGIN);
            }
        }
    }

    #[test]
    fn a_click_finds_the_cover_drawn_there() {
        let l = Layout::new(634.0, 6, 20).scrolled(1, 2);
        let mid = |b: Box4| (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
        assert_eq!(l.hit(mid(l.slot(Zone::Fav, 3))), Some((Zone::Fav, 3)));
        assert_eq!(l.hit(mid(l.slot(Zone::All, 8))), Some((Zone::All, 8)));
        assert_eq!(l.visible(Zone::All), 8..20);
        assert_eq!(l.visible(Zone::Fav), 1..5);
        // O vão entre as capas não é de ninguém.
        let b = l.slot(Zone::All, 8);
        assert_eq!(l.hit((b.0 + b.2 + 3.0, b.1 + 5.0)), None);
    }

    #[test]
    fn the_favorite_arrows_only_exist_when_they_do_not_fit() {
        let at = (kit::GLASS_W - MARGIN as f32 - 10.0, 90.0);
        assert_eq!(tool_at(&Layout::new(634.0, 4, 9), at, false), None);
        let l = Layout::new(634.0, 5, 9);
        assert_eq!(tool_at(&l, at, false), Some(Tool::Arrow(true)));
        assert_eq!(tool_at(&l, (600.0, 47.0), false), Some(Tool::Search));
        assert_eq!(tool_at(&l, (380.0, 47.0), false), Some(Tool::Album));
    }
}
