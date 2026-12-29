//! Gabinete: geometry (extraído de `cabinet.rs`, sem mudança de comportamento).

use super::*;

/// The bounding box of pixels with any alpha, in texture pixels — an
/// image-sized box when the art has no transparency at all. Scans at most
/// one pass over the RGBA buffer (art textures are loaded once).
pub(super) fn content_bbox(w: u32, h: u32, rgba: &[u8]) -> (u32, u32, u32, u32) {
    let (mut min_x, mut min_y) = (w, h);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    let mut seen = false;
    for y in 0..h {
        for x in 0..w {
            if rgba[((y * w + x) * 4 + 3) as usize] > 16 {
                seen = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    if !seen {
        return (0, 0, w, h);
    }
    (min_x, min_y, max_x - min_x + 1, max_y - min_y + 1)
}

pub(super) fn resolve_aspect(a: f32) -> f32 {
    if a > 0.0 {
        a
    } else {
        4.0 / 3.0
    }
}

pub(super) fn centered_in(area: Rect, w: u32, h: u32) -> Rect {
    let x = area.x() + (area.width() as i32 - w as i32) / 2;
    let y = area.y() + (area.height() as i32 - h as i32) / 2;
    Rect::new(x, y, w, h)
}

/// Largest `aspect`-shaped rect that fits inside `area`, centered in it. Fills
/// the height unless that would overflow the width, then fills the width.
pub(super) fn fit_aspect_in(area: Rect, aspect: f32) -> Rect {
    let mut h = area.height();
    let mut w = (h as f32 * aspect).round() as u32;
    if w > area.width() {
        w = area.width();
        h = (w as f32 / aspect).round() as u32;
    }
    centered_in(area, w, h)
}

/// Where the cabinet actually draws within the real window/display: the
/// whole display when its shape is in the 16:10..16:9 band (Steam Deck's
/// 1280x800, laptops, modern TVs — the composition draws proportionally, so
/// the cabinet simply gets a touch taller), centered otherwise: displays
/// outside the band keep the largest 16:9 rect that fits — an ultrawide
/// monitor gets letterbox bars on the sides instead of a stretched-wide
/// cabinet. `screen_area`/`panel_rect` (and everything downstream) only
/// ever see this rect's width/height, never the raw output size.
pub(super) fn cabinet_canvas_rect(out_w: u32, out_h: u32) -> Rect {
    const MIN_ASPECT: f32 = 1.6; // 16:10 — Steam Deck
    const MAX_ASPECT: f32 = 16.0 / 9.0;
    let out_aspect = out_w as f32 / out_h.max(1) as f32;
    let aspect = out_aspect.clamp(MIN_ASPECT, MAX_ASPECT);
    fit_aspect_in(Rect::new(0, 0, out_w, out_h), aspect)
}

/// The cabinet opening: the window inset by the bezel fractions (a wider chin).
pub(super) fn screen_area(out_w: u32, out_h: u32) -> Rect {
    let sx = (out_w as f32 * BEZEL_SIDE).round() as i32;
    let ty = (out_h as f32 * BEZEL_TOP).round() as i32;
    let by = (out_h as f32 * BEZEL_CHIN).round() as i32;
    let w = (out_w as i32 - 2 * sx).max(16) as u32;
    let h = (out_h as i32 - ty - by).max(16) as u32;
    Rect::new(sx, ty, w, h)
}

/// O vidro da TV ao lado do painel: 4:3 como a imagem do jogo, para a TV
/// ser a mesma com o console ligado, desligado, na estante e nas
/// configurações. Encosta no queixo e centra a sobra dos lados.
pub(super) fn tube_area(cab_w: u32, out_h: u32) -> Rect {
    let area = screen_area(cab_w, out_h);
    let r = fit_aspect_in(area, 4.0 / 3.0);
    Rect::new(
        r.x(),
        (area.bottom() - r.height() as i32).max(area.y()),
        r.width(),
        r.height(),
    )
}

/// A four-quad ring from the window edge (cabinet colour) to the recessed
/// screen edge (near-black), so the screen sits in a shadowed well.
pub(super) fn build_bezel_mesh(
    out_w: u32,
    out_h: u32,
    screen: Rect,
    key: (u32, u32, Rect),
) -> BezelMesh {
    let norm = |c: (u8, u8, u8)| {
        FColor::RGBA(
            c.0 as f32 / 255.0,
            c.1 as f32 / 255.0,
            c.2 as f32 / 255.0,
            1.0,
        )
    };
    let (cab, rec) = (norm(CABINET), norm(RECESS));
    let z = sdl3::render::FPoint::new(0.0, 0.0);
    let vtx = |x: i32, y: i32, c: FColor| Vertex {
        position: sdl3::render::FPoint::new(x as f32, y as f32),
        color: c,
        tex_coord: z,
    };

    let (or, ob) = (out_w as i32, out_h as i32);
    let (il, it, ir, ib) = (screen.left(), screen.top(), screen.right(), screen.bottom());

    let verts = vec![
        vtx(0, 0, cab),
        vtx(or, 0, cab),
        vtx(or, ob, cab),
        vtx(0, ob, cab), // 0..3 outer
        vtx(il, it, rec),
        vtx(ir, it, rec),
        vtx(ir, ib, rec),
        vtx(il, ib, rec), // 4..7 inner
    ];
    #[rustfmt::skip]
    let indices = vec![
        0, 1, 5, 0, 5, 4, // top
        1, 2, 6, 1, 6, 5, // right
        2, 3, 7, 2, 7, 6, // bottom
        3, 0, 4, 3, 4, 7, // left
    ];
    let mut verts = verts;
    let mut indices = indices;
    add_speaker_grilles(&mut verts, &mut indices, screen, out_w);
    BezelMesh {
        verts,
        indices,
        key,
    }
}

/// As caixas de som estéreo: uma faixa escura arredondada em cada lateral
/// da moldura, furada por uma grade de pontos pretos — fica na malha da
/// moldura, então sai de graça em todo caminho que a desenha. Some quando
/// a lateral é estreita demais para caber a faixa com folga.
fn add_speaker_grilles(verts: &mut Vec<Vertex>, indices: &mut Vec<i32>, screen: Rect, out_w: u32) {
    const PLATE: (u8, u8, u8) = (31, 29, 27);
    const LIP: (u8, u8, u8) = (52, 49, 45);
    const HOLE: (u8, u8, u8) = (5, 5, 5);
    const PITCH: i32 = 8;
    const HOLE_R: f32 = 1.7;
    let side = screen.left().min(out_w as i32 - screen.right());
    if side < 28 {
        return;
    }
    // Medidas do desenho: 12×456 ao lado de um vidro de 636, 20×624 ao lado
    // de um de 861 — a largura acompanha a altura do vidro, não a lateral.
    let sh = screen.height() as f32;
    let w = ((12.0 + (sh - 636.0) * 8.0 / 225.0).max(10.0) as i32).min(side - 12);
    let h = (sh * 0.72).round() as i32;
    let top = screen.top() + (sh * 0.12).round() as i32;
    let edge = ((side - w) as f32 * 0.42).round() as i32;
    let col = |c: (u8, u8, u8)| {
        FColor::RGBA(
            c.0 as f32 / 255.0,
            c.1 as f32 / 255.0,
            c.2 as f32 / 255.0,
            1.0,
        )
    };
    let z = sdl3::render::FPoint::new(0.0, 0.0);
    let mut poly = |pts: &[(f32, f32)], c: FColor| {
        // leque convexo a partir do primeiro ponto
        let base = verts.len() as i32;
        for &(x, y) in pts {
            verts.push(Vertex {
                position: sdl3::render::FPoint::new(x, y),
                color: c,
                tex_coord: z,
            });
        }
        for i in 1..pts.len() as i32 - 1 {
            indices.extend_from_slice(&[base, base + i, base + i + 1]);
        }
    };
    // a faixa: retângulo com pontas em meia-lua (raio = meia largura)
    let pill = |x: i32, y: i32, w: i32, h: i32| -> Vec<(f32, f32)> {
        let r = w as f32 / 2.0;
        let (cx, top_c, bot_c) = (x as f32 + r, y as f32 + r, (y + h) as f32 - r);
        let mut pts = Vec::with_capacity(34);
        for i in 0..=16 {
            let a = std::f32::consts::PI * i as f32 / 16.0;
            pts.push((cx - r * a.cos(), top_c - r * a.sin()));
        }
        for i in 0..=16 {
            let a = std::f32::consts::PI * i as f32 / 16.0;
            pts.push((cx + r * a.cos(), bot_c + r * a.sin()));
        }
        pts
    };
    let lefts = [edge, out_w as i32 - edge - w];
    let r = w as f32 / 2.0;
    for x in lefts {
        poly(&pill(x, top + 1, w, h), col(LIP));
        poly(&pill(x, top, w, h), col(PLATE));
        // os furos do `background-size: 8px` (centros a 6 px da borda),
        // só os que caem dentro da faixa arredondada
        let (cx0, top_c, bot_c) = (x as f32 + r, top as f32 + r, (top + h) as f32 - r);
        let inside = |px: f32, py: f32| {
            let cy = py.clamp(top_c, bot_c);
            let (dx, dy) = (px - cx0, py - cy);
            (dx * dx + dy * dy).sqrt() <= r - HOLE_R - 0.5
        };
        let mut j = 0;
        while 6 + j * PITCH < h {
            let mut i = 0;
            while 6 + i * PITCH < w {
                let (cx, cy) = (
                    x as f32 + (6 + i * PITCH) as f32,
                    top as f32 + (6 + j * PITCH) as f32,
                );
                if inside(cx, cy) {
                    let oct: Vec<(f32, f32)> = (0..8)
                        .map(|k| {
                            let a = std::f32::consts::TAU * (k as f32 + 0.5) / 8.0;
                            (cx + HOLE_R * a.cos(), cy + HOLE_R * a.sin())
                        })
                        .collect();
                    poly(&oct, col(HOLE));
                }
                i += 1;
            }
            j += 1;
        }
    }
}

/// Build a textured grid over `dst` whose vertex positions are barrel-distorted
/// (edges bow out, corners pull in) with an edge vignette baked into the vertex
/// colours. Texture coordinates stay a plain grid, so the picture — not just the
/// outline — curves. `alpha` (1.0 normally) lets a caller fade the whole tube in.
pub(super) fn build_crt_mesh(dst: Rect, alpha: f32) -> CrtMesh {
    let n = CRT_GRID;
    let warp = CRT_WARP;
    let (ox, oy) = (dst.x() as f32, dst.y() as f32);
    let (dw, dh) = (dst.width() as f32, dst.height() as f32);

    let mut verts = Vec::with_capacity((n + 1) * (n + 1));
    for j in 0..=n {
        for i in 0..=n {
            let u = i as f32 / n as f32; // 0..1 texture / grid coord
            let v = j as f32 / n as f32;
            let cx = u * 2.0 - 1.0; // -1..1
            let cy = v * 2.0 - 1.0;

            // Barrel: corners move toward the centre, mid-edges stay put.
            let dx = cx * (1.0 - warp * cy * cy);
            let dy = cy * (1.0 - warp * cx * cx);

            let px = ox + (dx * 0.5 + 0.5) * dw;
            let py = oy + (dy * 0.5 + 0.5) * dh;

            let r2 = (cx * cx + cy * cy).min(2.0) / 2.0;
            let shade = (1.0 - CRT_VIGNETTE * r2 * r2).clamp(0.0, 1.0);

            verts.push(Vertex {
                position: sdl3::render::FPoint::new(px, py),
                color: FColor::RGBA(shade, shade, shade, alpha),
                tex_coord: sdl3::render::FPoint::new(u, v),
            });
        }
    }

    let stride = (n + 1) as i32;
    let mut indices = Vec::with_capacity(n * n * 6);
    for j in 0..n as i32 {
        for i in 0..n as i32 {
            let a = j * stride + i;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }

    CrtMesh {
        verts,
        indices,
        dst,
    }
}
