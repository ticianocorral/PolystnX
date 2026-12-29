//! Fotos de todas as cenas do jogo (painel, console, caderno, diálogos e
//! memory cards) com dados inventados, sem ROM nem núcleo:
//! `cargo run -p polystnx-app --example game_shots -- <pasta> [largura altura]`.
use std::path::{Path, PathBuf};

use polystnx_platform::{
    Cabinet, CardEntry, CardSaveRow, CardsView, FrameRef, Osk, PanelButton, PixelFormat, Platform,
    TextField, TvControl,
};

fn err(e: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(e.to_string())
}

/// Um "quadro de jogo" qualquer: céu em degradê, chão e um sol.
fn game_frame() -> Vec<u8> {
    let mut px = Vec::with_capacity(320 * 240 * 4);
    for y in 0..240i32 {
        for x in 0..320i32 {
            let sun = (x - 230).pow(2) + (y - 70).pow(2) < 900;
            let (r, g, b) = if sun {
                (250, 210, 120)
            } else if y > 165 {
                let line = (y - 165) % 14 < 1 || (x - 160) * 20 / (y - 150) % 12 == 0;
                if line {
                    (90, 120, 190)
                } else {
                    (24, 34, 70)
                }
            } else {
                (60 + y / 2, 50 + y / 3, 120 + y / 4)
            };
            px.extend_from_slice(&[b as u8, g as u8, r as u8, 255]);
        }
    }
    px
}

fn cards() -> CardsView {
    let icon = |tint: u8| {
        (0..256u32)
            .flat_map(|i| {
                let on = (i % 16 + i / 16) % 5 != 0;
                [if on { 230 } else { 0 }, tint, 60, if on { 255 } else { 0 }]
            })
            .collect::<Vec<u8>>()
    };
    let card = |name: &str, saves: Vec<CardSaveRow>, used: &[u8]| CardEntry {
        name: name.into(),
        valid: true,
        used: used.to_vec(),
        saves,
    };
    let save = |title: &str, detail: &str, tint| CardSaveRow {
        title: title.into(),
        detail: detail.into(),
        icon: Some(icon(tint)),
    };
    CardsView {
        cards: vec![
            card(
                "Luta",
                vec![
                    save("Tekken 3", "SLUS-00402, blocos 1 a 3", 150),
                    save("Corrida Exemplo", "SLUS-01234, bloco 4", 70),
                ],
                &[1, 2, 3, 4],
            ),
            card("RPGs", vec![], &[]),
            CardEntry {
                name: "quebrado".into(),
                ..CardEntry::default()
            },
        ],
        selected: 0,
        seated: Some(1),
        confirm_delete: false,
    }
}

fn slots(n: u8, used: &[u8]) -> Vec<(String, bool)> {
    (1..=n)
        .map(|s| match used.contains(&s) {
            true => (format!("Slot {s} (27/12 21:4{})", s % 10), true),
            false => (format!("Slot {s} (vazio)"), s % 2 == 0),
        })
        .collect()
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap_or_else(|| "/tmp/game-shots".into()));
    let mut size = |d: u32| args.next().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, h) = (size(1280), size(800));
    std::fs::create_dir_all(&out)?;
    let plat = Platform::new().map_err(err)?;
    let mut cab = plat
        .create_cabinet("PolyStnX", w.min(1920), h.min(1080), false)
        .map_err(err)?;
    cab.set_capture_size(Some((w, h)));
    let at = |name: &str| out.join(format!("{name}-{w}x{h}.bmp"));
    let pixels = game_frame();
    let frame = FrameRef {
        width: 320,
        height: 240,
        pitch: 320 * 4,
        format: PixelFormat::Xrgb8888,
        pixels: &pixels,
    };
    let play =
        |cab: &mut Cabinet, path: &Path| cab.capture_bmp(&frame, 4.0 / 3.0, path).map_err(err);

    polystnx_app::console_art::load_brand_images(&mut cab);
    let (dw, dh, disc) = polystnx_app::generic_disc::generic_disc("Tekken 3");
    cab.set_panel(
        None,
        Some((dw, dh, disc.as_slice())),
        "Tekken 3",
        &[
            (PanelButton::Notebook, "Notas".into(), true),
            (PanelButton::PrintScreen, "Print".into(), true),
            (PanelButton::SaveState, "Salvar".into(), true),
            (PanelButton::LoadState, "Carregar".into(), true),
        ],
    );
    cab.set_drive(false, true);
    cab.set_session_time(std::time::Duration::from_secs(2538));
    cab.capture_static_bmp(0.0, &at("desligado")).map_err(err)?;

    cab.set_powered(true);
    cab.set_card_labels(Some("RPGs"));
    play(&mut cab, &at("jogo"))?;

    let shot: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
    let note = "Golpe do Jin: frente, frente, triângulo. Contra o King, abaixar no segundo soco.";
    cab.set_notes(
        Some((320, 240, &shot)),
        "chefe final",
        Some(note),
        (1, 3),
        (1, 2),
    );
    cab.flash_ch3(std::time::Duration::from_secs(9));
    cab.push_osd(
        &["CARD: RPGs", "encaixado no console"],
        std::time::Duration::from_secs(9),
    );
    play(&mut cab, &at("fixados"))?;
    cab.set_drive(true, true);
    cab.set_notes(None, "", Some(note), (1, 1), (1, 1));
    play(&mut cab, &at("tampa-aberta"))?;
    cab.set_drive(false, true);
    cab.set_notes(Some((320, 240, &shot)), "chefe final", None, (2, 3), (1, 1));

    cab.set_pause_note("Tekken 3", 15);
    cab.set_pause_page(0, true, "final do torneio", Some((320, 240, &shot)));
    cab.set_pause_text_page(0, false, Some(note));
    cab.capture_pause_bmp(&at("caderno")).map_err(err)?;
    cab.set_pause_page(3, false, "", None);
    cab.set_pause_text_page(3, false, None);
    cab.capture_pause_bmp(&at("caderno-vazio")).map_err(err)?;
    cab.set_pause_draft(
        Some("Treinar o contra-ataque"),
        120,
        "editando anotação (deixe vazio para apagar)",
    );
    cab.capture_pause_bmp(&at("caderno-escrevendo"))
        .map_err(err)?;
    cab.set_pause_draft(None, 0, "");

    cab.set_modal("Salvar estado", &slots(10, &[1, 2]));
    cab.move_modal_cursor(0, 1);
    cab.capture_modal_bmp(&at("salvar")).map_err(err)?;
    cab.clear_modal();
    cab.set_modal("Onde salvar o print?", &slots(15, &[1, 3, 4]));
    cab.capture_modal_bmp(&at("print")).map_err(err)?;
    cab.set_modal_draft(Some("final do torneio"), 40, "nome do print (opcional)");
    cab.capture_modal_bmp(&at("print-nome")).map_err(err)?;
    let mut osk = Osk::new();
    osk.begin(true);
    let field = TextField::new("final do torneio", 40, false);
    cab.set_osk(Some((&osk, &field, "nome do print (opcional)")));
    cab.capture_modal_bmp(&at("print-teclado")).map_err(err)?;
    cab.set_osk(None);
    cab.clear_modal();

    let rows = [
        "Continuar",
        "Salvar estado",
        "Carregar estado",
        "Tirar print",
        "Notas",
        "Memory cards",
        "Ligar o ANALOG",
        "Abrir a tampa",
        "Reset",
        "Desligar",
        "Voltar à estante",
        "Sair do app",
    ];
    cab.set_modal("Menu do jogo", &rows.map(|r| (r.to_string(), true)));
    cab.move_modal_cursor(0, 1);
    cab.capture_modal_bmp(&at("menu-do-jogo")).map_err(err)?;
    cab.clear_modal();

    let mut view = cards();
    cab.set_cards(view.clone());
    cab.capture_modal_bmp(&at("cards")).map_err(err)?;
    view.confirm_delete = true;
    cab.set_cards(view.clone());
    cab.capture_modal_bmp(&at("cards-apagar")).map_err(err)?;
    view.confirm_delete = false;
    view.selected = 1;
    cab.set_cards(view);
    cab.capture_modal_bmp(&at("cards-encaixado")).map_err(err)?;
    cab.clear_modal();

    cab.apply_tv_control(TvControl::VolUp);
    play(&mut cab, &at("volume"))?;
    cab.apply_tv_control(TvControl::Menu);
    play(&mut cab, &at("menu-imagem"))?;
    println!("fotos em {}", out.display());
    Ok(())
}
