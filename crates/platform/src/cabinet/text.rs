//! Gabinete: text (extraído de `cabinet.rs`, sem mudança de comportamento).

use super::*;

/// Map a char to its column in the font atlas; anything outside the covered
/// range (or with no glyph in the font) falls back to `?`.
pub(super) fn glyph_index(ch: char) -> u32 {
    let c = atlas_char(ch) as u32;
    if (GLYPH_FIRST..=GLYPH_LAST).contains(&c) {
        c - GLYPH_FIRST
    } else {
        '?' as u32 - GLYPH_FIRST
    }
}

/// Copies fixas e strings dinâmicas (changelog do GitHub, títulos de jogo,
/// status) trazem pontuação tipográfica e setas fora do atlas — cada uma vira
/// o glifo ASCII mais próximo em vez do `?` (plan revision: "corrigir copy
/// com ? que estao aparecendo no app"). Só mapeia o que está FORA de
/// 0x20..=0xFF: o que o Latin-1 já cobre usa o glifo de verdade.
pub(super) fn atlas_char(ch: char) -> char {
    match ch {
        '–' | '—' | '•' => '-',
        '…' => '.',
        '‹' | '←' => '<',
        '›' | '→' => '>',
        '↑' => '^',
        '↓' => 'v',
        '‘' | '’' => '\'',
        '“' | '”' => '"',
        '\u{3000}' => ' ',
        // full-width (Ａ→A, １→1): espelho fixo do ASCII, 0xFEE0 abaixo.
        c if (0xFF01..=0xFF5E).contains(&(c as u32)) => {
            char::from_u32(c as u32 - 0xFEE0).unwrap_or('?')
        }
        c => c,
    }
}

/// Line-count math shared by [`Cabinet::text_wrapped`]'s layout and
/// [`Cabinet::wrapped_height`]. Mirrors the wrap loop: greedy word packing into
/// `cols` chars, hard-splitting any word longer than a line.
pub(super) fn wrapped_height(max_w: u32, scale: u32, s: &str) -> i32 {
    let cols = (max_w / (GLYPH_W * scale)).max(1) as usize;
    let row = (GLYPH_H * scale) as i32;
    let mut lines = 0i32;
    let mut len = 0usize;
    let mut open = false;
    for word in s.split_whitespace() {
        let word_len = word.chars().count();
        if open && len + 1 + word_len > cols {
            lines += 1;
            len = 0;
            open = false;
        }
        if open {
            len += 1;
        }
        len += word_len;
        open = true;
        while len > cols {
            lines += 1;
            len -= cols;
        }
    }
    if open {
        lines += 1;
    }
    lines * (row + 2)
}

/// Rasterize the covered Unicode range once into one wide texture strip —
/// each cell holds one anti-aliased glyph (alpha = the crate's per-pixel
/// intensity, RGB left white so every draw call tints it via
/// `set_color_mod`), left-aligned in its `GLYPH_W`-wide cell exactly like
/// the atlas the old bitmap font used, just with grayscale edges instead of
/// hard 1-bit ones.
pub(super) fn build_font_atlas(canvas: &mut WindowCanvas) -> Result<Tex, PlatformError> {
    let w = GLYPH_COLS * GLYPH_W;
    let h = GLYPH_H;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for i in 0..GLYPH_COLS {
        let Some(ch) = char::from_u32(GLYPH_FIRST + i) else {
            continue;
        };
        let Some(glyph) = get_raster(ch, FONT_WEIGHT, FONT_HEIGHT) else {
            continue;
        };
        for (row, line) in glyph.raster().iter().enumerate().take(h as usize) {
            for (col, &v) in line.iter().enumerate().take(GLYPH_W as usize) {
                if v == 0 {
                    continue;
                }
                let px = i * GLYPH_W + col as u32;
                let o = ((row as u32 * w + px) * 4) as usize;
                rgba[o..o + 4].copy_from_slice(&[255, 255, 255, v]);
            }
        }
    }
    let mut tex = canvas
        .create_texture_static(SdlFormat::RGBA32, w, h)
        .map(Tex::new)
        .map_err(|e| PlatformError::Sdl(e.to_string()))?;
    tex.update(None, &rgba, (w * 4) as usize)
        .map_err(|e| PlatformError::Sdl(e.to_string()))?;
    tex.set_blend_mode(BlendMode::Blend);
    tex.set_scale_mode(SdlScaleMode::Nearest);
    Ok(tex)
}
