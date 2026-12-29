//! The dev-mode menu (plan revision: "por enquanto criar menu em branco
//! apenas com o botão voltar", depois: "coloque uma opção no dev mode para
//! baixar e instalar esse zip - instalar assets exemplo - demonstrar
//! funcionamento do emulador") — behind the idle panel's "Dev" button,
//! which itself only exists once the Konami code has been entered on the
//! idle screen. Downloads the example package (one ROM + its cover/logo/
//! cartridge/back-cover art) into the app root so a fresh install has
//! something to play with.

use polystnx_platform::tr;
use std::io::Read;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::Result;
use polystnx_platform::{kit, Cabinet, MenuMode, MenuNav, Platform, Screen, Ui, WindowButton};

use crate::dirs;

/// URL do pacote de exemplo (`exemplo-platformer-example.zip`: o
/// platformer open source + `roms/` + `assets/` dele, commitado no repositório
/// para demonstrar o emulador). É o arquivo cru do próprio repo — o repo
/// precisa estar público e o push em dia. `PSX_XPERIENCE_EXEMPLO_ZIP_URL`
/// sobrepõe (servidor local nos testes).
pub const EXEMPLO_ZIP_URL: &str = "";

fn exemplo_zip_url() -> String {
    std::env::var("PSX_XPERIENCE_EXEMPLO_ZIP_URL").unwrap_or_else(|_| EXEMPLO_ZIP_URL.to_string())
}

/// Progress/result reported by the install worker thread.
enum InstallMsg {
    Progress {
        downloaded: u64,
        total: Option<u64>,
    },
    /// Instalado com sucesso — quantidade de arquivos gravados.
    Done(usize),
    Failed(String),
}

const BG: (u8, u8, u8) = (21, 18, 15);
const DIM: kit::Rgb = kit::LABEL;
const GREEN: kit::Rgb = (70, 224, 106);

/// Os botões do menu nas medidas do vidro (846 de largura): instalar,
/// desempenho e voltar — a mesma conta para desenhar e para o clique.
const INSTALL: kit::Box4 = (168.0, 230.0, 510.0, 48.0);
const PERF: kit::Box4 = (168.0, 290.0, 510.0, 48.0);
const VOLTAR: kit::Box4 = (323.0, 470.0, 200.0, 44.0);

fn on_glass(b: kit::Box4, w: u32) -> (i32, i32, u32, u32) {
    let k = w as f32 / kit::GLASS_W;
    let r = |v: f32| (v * k).round();
    (r(b.0) as i32, r(b.1) as i32, r(b.2) as u32, r(b.3) as u32)
}

fn draw(d: &mut Screen, sel: usize, busy: bool, perf: bool, status: &str, color: kit::Rgb) {
    let mut p = d.pen(kit::GLASS_W);
    p.caption(168.0, 150.0, tr!("Dev mode", "Modo dev"));
    p.text(
        168.0,
        168.0,
        Ui::new(27.0, kit::INK).bold(),
        tr!("Tools", "Ferramentas"),
    );
    let perf_label = tr!(
        format!(
            "Performance info: {}",
            if perf {
                tr!("on", "ligado")
            } else {
                tr!("off", "desligado")
            }
        ),
        format!(
            "Infos de desempenho: {}",
            if perf {
                tr!("on", "ligado")
            } else {
                tr!("off", "desligado")
            }
        )
    );
    let rows = [
        (
            INSTALL,
            tr!("Install the example assets", "Instalar assets de exemplo"),
            !busy,
        ),
        (PERF, &perf_label, true),
    ];
    for (i, (b, label, on)) in rows.into_iter().enumerate() {
        if i == sel && on {
            p.accent(b, label, "A");
        } else {
            p.soft(b, label, "", on);
        }
    }
    let st = Ui::new(14.0, color);
    for (i, line) in p.wrap(st, status, 510.0).iter().enumerate() {
        p.center(423.0, 366.0 + i as f32 * 21.0, st, line);
    }
    p.soft(VOLTAR, tr!("Back", "Voltar"), "B", true);
}

fn in_rect(x: i32, y: i32, r: (i32, i32, u32, u32)) -> bool {
    x >= r.0 && y >= r.1 && (x - r.0) < r.2 as i32 && (y - r.1) < r.3 as i32
}

/// Run the dev menu until the player backs out. Returns `Ok(true)` when the
/// app should quit altogether (window closed here), `Ok(false)` to return to
/// the idle screen — same contract as the settings screen's `run`.
pub fn run(plat: &mut Platform, cab: &mut Cabinet) -> Result<bool> {
    let frame = crate::runner::UI_FRAME;
    let mut next = Instant::now() + frame;

    let mut rx: Option<Receiver<InstallMsg>> = None;
    // Status line under the button — hint while idle, live progress while
    // downloading, outcome afterwards (kept until the next attempt).
    let mut status = String::from(tr!(
        "downloads a pack with one ROM and its assets",
        "baixa um pacote com uma rom e os assets dela"
    ));
    let mut status_color = DIM;
    let mut busy = false;
    // Seleção (gamepad): 0 = instalar, 1 = infos de desempenho. Clique
    // ativa direto; Confirm/Up/Down andam a seleção.
    let mut sel = 0usize;

    loop {
        if let Some(r) = &rx {
            match r.try_recv() {
                Ok(InstallMsg::Progress { downloaded, total }) => {
                    let mb = downloaded as f64 / 1_048_576.0;
                    status = match total {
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
                Ok(InstallMsg::Done(n)) => {
                    rx = None;
                    busy = false;
                    status_color = GREEN;
                    status = tr!(
                        format!("installed! {n} files: click refresh on the shelf to see the game"),
                        format!(
                            "instalado! {n} arquivos — clique atualizar na estante para ver o jogo"
                        )
                    );
                }
                Ok(InstallMsg::Failed(e)) => {
                    rx = None;
                    busy = false;
                    status_color = (240, 120, 110);
                    status = tr!(format!("failed: {e}"), format!("falha: {e}"));
                }
                Err(TryRecvError::Disconnected) => {
                    rx = None;
                    busy = false;
                }
                Err(TryRecvError::Empty) => {}
            }
        }

        let m = plat.poll_menu(MenuMode::Nav);
        if m.quit {
            return Ok(true);
        }
        let mut start = false;
        let mut toggle_perf = false;
        if !busy {
            // Confirm ativa o botão SELECIONADO; Up/Down alternam entre os
            // dois (instalar / infos de desempenho).
            for n in &m.nav {
                match n {
                    MenuNav::Confirm => {
                        if sel == 0 {
                            start = true;
                        } else {
                            toggle_perf = true;
                        }
                    }
                    MenuNav::Up | MenuNav::Down => sel = 1 - sel,
                    MenuNav::Back => return Ok(false),
                    _ => {}
                }
            }
            if let Some((x, y)) = m.click {
                let (ox, oy) = cab.window_to_output(x, y);
                cab.try_tv_click(ox, oy);
                if cab.click_window_button(ox, oy) == Some(WindowButton::Close) {
                    return Ok(true);
                }
                if let Some((sx, sy)) = cab.hit_screen_point(ox, oy) {
                    let (w, _) = cab.glass_size();
                    if in_rect(sx, sy, on_glass(INSTALL, w)) {
                        start = true;
                    }
                    if in_rect(sx, sy, on_glass(PERF, w)) {
                        toggle_perf = true;
                    }
                    if in_rect(sx, sy, on_glass(VOLTAR, w)) {
                        return Ok(false);
                    }
                }
            }
        } else if m.nav.iter().any(|n| matches!(n, MenuNav::Back)) {
            return Ok(false);
        }
        if toggle_perf {
            let on = !cab.perf_overlay();
            cab.set_perf_overlay(on);
            status_color = GREEN;
            status = tr!(
                format!(
                    "performance info {}: shown at the top of the TV while playing",
                    if on {
                        tr!("ON", "LIGADO")
                    } else {
                        tr!("OFF", "DESLIGADO")
                    }
                ),
                format!(
                    "infos de desempenho {} — aparece no topo da tv durante o jogo",
                    if on {
                        tr!("ON", "LIGADO")
                    } else {
                        tr!("OFF", "DESLIGADO")
                    }
                )
            );
        }
        if start {
            let (tx, r) = mpsc::channel();
            std::thread::spawn(move || install_worker(tx));
            rx = Some(r);
            busy = true;
            status_color = DIM;
            status = tr!("downloading...", "baixando...").to_string();
        }

        let status = status.clone();
        let status_color = status_color;
        let busy = busy;
        let sel = sel;
        let perf_on = cab.perf_overlay();
        let render = move |d: &mut Screen| {
            draw(d, sel, busy, perf_on, &status, status_color);
        };
        cab.frame_idle_2d(BG, render);
        crate::runner::pace_ui(&mut next, frame, plat, cab);
    }
}

fn install_worker(tx: mpsc::Sender<InstallMsg>) {
    let msg = match try_install(&exemplo_zip_url(), &dirs::app_root(), &tx) {
        Ok(n) => InstallMsg::Done(n),
        Err(e) => InstallMsg::Failed(e),
    };
    let _ = tx.send(msg);
}

/// Download the example package and hand the bytes to `install_bytes`.
fn try_install(
    url: &str,
    root: &Path,
    tx: &mpsc::Sender<InstallMsg>,
) -> std::result::Result<usize, String> {
    if url.is_empty() {
        return Err(tr!(
            "the example pack has no URL yet: set EXEMPLO_ZIP_URL in devmenu.rs",
            "pacote de exemplo ainda sem URL — defina EXEMPLO_ZIP_URL em devmenu.rs"
        )
        .to_string());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build();
    let resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let total = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok());
    let mut bytes = Vec::new();
    let mut reader = resp.into_reader();
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > MAX_PACKAGE_BYTES as usize {
            return Err(tr!(
                "download larger than expected, stopped",
                "download maior que o esperado — abortado"
            )
            .to_string());
        }
        let _ = tx.send(InstallMsg::Progress {
            downloaded: bytes.len() as u64,
            total,
        });
    }

    install_bytes(&bytes, root, tx)
}

/// Teto do pacote de exemplo — baixado e descompactado (ROMs homebrew e
/// artes: dezenas de MB; 1 GB é teto anti-disco-cheio, não tamanho esperado).
const MAX_PACKAGE_BYTES: u64 = 1024 * 1024 * 1024;

/// Unpack an already-downloaded example package into `root` — only entries
/// under `roms/` and `assets/` are installed (o LEIA-ME é instrução de
/// extração manual, não conteúdo), and every path is checked against `..`/
/// absolute escapes before anything touches the disk. Overwrites: instalar
/// de novo é idempotente por design.
fn install_bytes(
    bytes: &[u8],
    root: &Path,
    _tx: &mpsc::Sender<InstallMsg>,
) -> std::result::Result<usize, String> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut installed = 0usize;
    let mut written = 0u64;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let Ok(name) = file.name().map(|n| n.into_owned()) else {
            continue;
        };
        if file.is_dir() || name.starts_with('.') || name.contains("__MACOSX") {
            continue;
        }
        let rel = Path::new(&name);
        if rel.is_absolute() || name.contains("..") {
            continue;
        }
        if !(rel.starts_with("roms") || rel.starts_with("assets")) {
            continue;
        }
        let dest = root.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Teto de expansão por entrada e no total: um zip de poucos KB não
        // enche o disco (zip bomb).
        let mut out = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
        let budget = MAX_PACKAGE_BYTES.saturating_sub(written);
        let n = std::io::copy(&mut (&mut file).take(budget + 1), &mut out)
            .map_err(|e| e.to_string())?;
        if n > budget {
            drop(out);
            let _ = std::fs::remove_file(&dest);
            return Err(tr!(
                "pack larger than expected when unzipped, stopped",
                "pacote maior que o esperado ao descompactar — abortado"
            )
            .to_string());
        }
        written += n;
        installed += 1;
    }
    if installed == 0 {
        return Err(tr!(
            "the zip has no roms/ or assets/, unexpected format",
            "o zip não tem roms/ nem assets/ — formato inesperado"
        )
        .to_string());
    }
    Ok(installed)
}

/// Headless preview of the dev menu (dev/testing) — one frame captured
/// through the tube into a BMP, exactly as `run` draws it.
pub fn capture_preview(cab: &mut Cabinet, path: &std::path::Path) -> Result<()> {
    let hint = tr!(
        "downloads a pack with one ROM and its assets",
        "baixa um pacote com uma rom e os assets dela"
    );
    let render = |d: &mut Screen| draw(d, 0, false, false, hint, DIM);
    cab.capture_idle_2d(BG, render, path)
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{install_bytes, try_install, InstallMsg};
    use std::io::{Read as _, Write as _};
    use std::sync::mpsc;

    fn zip_in_memory(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            for (name, data) in entries {
                w.start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                std::io::Write::write_all(&mut w, data).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn install_extracts_roms_and_assets_only() {
        let zip = zip_in_memory(&[
            ("roms/Demo.zip", b"PK-ROM" as &[u8]),
            ("assets/cover/Demo.png", b"PNG"),
            ("LEIA-ME.txt", b"instrucoes"),
            ("__MACOSX/._lixo", b"lixo"),
            ("../escapou.txt", b"nao"),
        ]);
        let root = tempfile_root("extract");
        std::fs::create_dir_all(&root).unwrap();
        let (tx, _rx) = mpsc::channel();
        let n = install_bytes(&zip, &root, &tx).unwrap();
        assert_eq!(n, 2, "só roms/ e assets/ contam");
        assert_eq!(
            std::fs::read(root.join("roms/Demo.zip")).unwrap(),
            b"PK-ROM"
        );
        assert!(root.join("assets/cover/Demo.png").is_file());
        assert!(!root.join("LEIA-ME.txt").exists());
        assert!(!root.join("escapou.txt").exists());
        assert!(!root.parent().unwrap().join("escapou.txt").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn install_reports_empty_zip_shape() {
        let zip = zip_in_memory(&[("LEIA-ME.txt", b"x")]);
        let root = tempfile_root("empty");
        std::fs::create_dir_all(&root).unwrap();
        let (tx, _rx) = mpsc::channel();
        let err = install_bytes(&zip, &root, &tx).unwrap_err();
        assert!(err.contains("roms/"), "erro inesperado: {err}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// Serve `payload` uma vez num socket 127.0.0.1 efêmero — o suficiente
    /// para o `try_install` fazer um HTTP real de ponta a ponta.
    fn serve_once(payload: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req = [0u8; 4096];
            let _ = stream.read(&mut req);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            stream.write_all(header.as_bytes()).unwrap();
            stream.write_all(&payload).unwrap();
        });
        (format!("http://{addr}/exemplo.zip"), handle)
    }

    #[test]
    fn install_downloads_over_http_with_progress() {
        // asset gordo o bastante para gerar mais de um chunk de progresso
        let big = vec![0xABu8; 300_000];
        let zip = zip_in_memory(&[
            ("roms/Demo.zip", b"PK-ROM" as &[u8]),
            ("assets/cover/Demo.png", &big),
        ]);
        let (url, server) = serve_once(zip.clone());
        let root = tempfile_root("http");
        std::fs::create_dir_all(&root).unwrap();
        let (tx, rx) = mpsc::channel();
        let n = try_install(&url, &root, &tx).unwrap();
        server.join().unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            std::fs::read(root.join("assets/cover/Demo.png"))
                .unwrap()
                .len(),
            300_000
        );
        // o canal trouxe progresso com o tamanho vindo do Content-Length
        let mut progress = 0;
        let mut saw_total = None;
        for m in rx.try_iter() {
            if let InstallMsg::Progress {
                downloaded: _,
                total,
            } = m
            {
                progress += 1;
                saw_total = total;
            }
        }
        assert!(progress >= 1, "nenhum Progress no canal");
        assert_eq!(saw_total, Some(zip.len() as u64));
        std::fs::remove_dir_all(&root).ok();
    }

    /// raiz temporária única por teste (sem dep de tempfile)
    fn tempfile_root(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "polystnx-devmenu-test-{}-{tag}",
            std::process::id()
        ))
    }
}
