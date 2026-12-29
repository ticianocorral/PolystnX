//! Gera o "Manual do console" - o PDF que o botão de mesmo nome da tela
//! inicial abre no tubo. As páginas são deitadas, na proporção da área do
//! leitor na TV: em pé, elas encolhiam até caber na altura e a letra ficava
//! pequena demais. O texto corre sozinho para a página seguinte.
//!
//! Cada página é desenhada aqui como bitmap (a Inter do próprio app, papel
//! creme, capturas de tela da pasta `packaging/manual-console/shots/`) e o
//! PDF sai como uma imagem JPEG por página.
//!
//! Rodar da raiz do repositório:
//! `cargo run -p polystnx-app --release --example gen_console_manual`
//! Saída: `crates/app/assets/console-manual-pt.pdf` (embutido no binário).
//! As capturas se refazem com os exemplos `menu_shots`, `game_shots` e
//! `fish_shot`.

use std::path::{Path, PathBuf};

use fontdue::{Font, FontSettings};
use image::imageops::{self, FilterType};
use image::{codecs::jpeg::JpegEncoder, Rgb, RgbImage};

const W: u32 = 1600;
const H: u32 = 1180;
const MARGEM: i32 = 84;
/// Onde o texto começa e até onde pode ir.
const TOPO: i32 = 104;
const FUNDO: i32 = H as i32 - 42;
const LARGURA: f32 = (W as i32 - MARGEM * 2) as f32;

// Paleta do papel e da tinta.
const PAPEL: Rgb<u8> = Rgb([242, 237, 227]);
const TINTA: Rgb<u8> = Rgb([34, 29, 25]);
const CORPO: Rgb<u8> = Rgb([58, 52, 45]);
const CINZA: Rgb<u8> = Rgb([122, 114, 103]);
const VERMELHO: Rgb<u8> = Rgb([200, 40, 48]);
const PRETO: Rgb<u8> = Rgb([26, 21, 18]);
const FILETE: Rgb<u8> = Rgb([214, 207, 193]);

// Tamanhos em pixels da página; na TV, em 1920x1080, saem a uns 70%.
const T_CORPO: f32 = 38.0;
const T_LEGENDA: f32 = 30.0;
const T_SUB: f32 = 42.0;
const T_TITULO: f32 = 64.0;
const LINHA: i32 = 50;

/// Quantos capítulos o índice lista.
const CAPITULOS: usize = 10;

/// A Inter do app, normal e negrito.
struct Fontes {
    normal: Font,
    negrito: Font,
}

impl Fontes {
    fn abrir() -> Self {
        let abrir = |b: &[u8]| Font::from_bytes(b, FontSettings::default()).expect("fonte");
        Self {
            normal: abrir(include_bytes!(
                "../../platform/assets/fonts/Inter-Regular.ttf"
            )),
            negrito: abrir(include_bytes!("../../platform/assets/fonts/Inter-Bold.ttf")),
        }
    }

    fn de(&self, negrito: bool) -> &Font {
        if negrito {
            &self.negrito
        } else {
            &self.normal
        }
    }

    fn largura(&self, negrito: bool, tam: f32, s: &str) -> f32 {
        let f = self.de(negrito);
        s.chars().map(|c| f.metrics(c, tam).advance_width).sum()
    }

    /// Escreve `s` com o topo da linha em `y`. Devolve a largura usada.
    #[allow(clippy::too_many_arguments)]
    fn escrever(
        &self,
        img: &mut RgbImage,
        x: f32,
        y: i32,
        negrito: bool,
        tam: f32,
        cor: Rgb<u8>,
        s: &str,
    ) -> f32 {
        let f = self.de(negrito);
        let base = y as f32 + tam * 0.97;
        let mut pen = x;
        for ch in s.chars() {
            let (m, alfa) = f.rasterize(ch, tam);
            let gx = pen.round() as i32 + m.xmin;
            let gy = base.round() as i32 - m.ymin - m.height as i32;
            for (i, &a) in alfa.iter().enumerate() {
                let (px, py) = (gx + (i % m.width) as i32, gy + (i / m.width) as i32);
                if a == 0 || px < 0 || py < 0 || px >= W as i32 || py >= H as i32 {
                    continue;
                }
                let dst = img.get_pixel_mut(px as u32, py as u32);
                let k = a as f32 / 255.0;
                for c in 0..3 {
                    dst[c] = (cor[c] as f32 * k + dst[c] as f32 * (1.0 - k)) as u8;
                }
            }
            pen += m.advance_width;
        }
        pen - x
    }

    /// Quebra as palavras (cada uma normal ou em negrito) em linhas.
    fn quebrar<'a>(&self, palavras: &[(bool, &'a str)], largura: f32) -> Vec<Vec<(bool, &'a str)>> {
        let mut linhas = vec![Vec::new()];
        let mut usado = 0.0;
        for &(b, p) in palavras {
            let w = self.largura(b, T_CORPO, p);
            let espaco = self.largura(false, T_CORPO, " ");
            if usado > 0.0 && usado + espaco + w > largura {
                linhas.push(Vec::new());
                usado = 0.0;
            }
            usado += w + if usado > 0.0 { espaco } else { 0.0 };
            linhas.last_mut().expect("linha").push((b, p));
        }
        linhas
    }
}

fn retangulo(img: &mut RgbImage, x: i32, y: i32, w: i32, h: i32, cor: Rgb<u8>) {
    for py in y.max(0)..(y + h).min(H as i32) {
        for px in x.max(0)..(x + w).min(W as i32) {
            img.put_pixel(px as u32, py as u32, cor);
        }
    }
}

/// "Termo - explicação": o termo sai em negrito, sem o traço.
fn termo(item: &str) -> Option<(&str, &str)> {
    let (a, b) = item.split_once(" - ")?;
    // "VOL - e VOL +" é o nome dos botões, não um termo.
    (a.chars().count() <= 45 && !a.ends_with("VOL")).then_some((a, b))
}

/// O manual sendo montado: as páginas prontas, a atual e o cursor vertical.
struct Manual {
    fontes: Fontes,
    paginas: Vec<RgbImage>,
    y: i32,
    capitulo: String,
    /// Em que página cada capítulo começou.
    indice: Vec<(String, usize)>,
}

impl Manual {
    fn novo(capa: RgbImage, fontes: Fontes) -> Self {
        Self {
            fontes,
            paginas: vec![capa],
            y: 0,
            capitulo: String::new(),
            indice: Vec::new(),
        }
    }

    fn img(&mut self) -> &mut RgbImage {
        self.paginas.last_mut().expect("página")
    }

    fn escrever(&mut self, x: f32, y: i32, b: bool, tam: f32, cor: Rgb<u8>, s: &str) -> f32 {
        let img = self.paginas.last_mut().expect("página");
        self.fontes.escrever(img, x, y, b, tam, cor, s)
    }

    /// Uma folha nova do mesmo capítulo.
    fn folha(&mut self) {
        self.paginas.push(RgbImage::from_pixel(W, H, PAPEL));
        let n = self.paginas.len().to_string();
        let cab = format!("PolyStnX  ·  {}", self.capitulo);
        self.escrever(MARGEM as f32, 32, false, T_LEGENDA, CINZA, &cab);
        let x = W as f32 - MARGEM as f32 - self.fontes.largura(true, T_LEGENDA, &n);
        self.escrever(x, 32, true, T_LEGENDA, CINZA, &n);
        retangulo(self.img(), MARGEM, 78, LARGURA as i32, 2, FILETE);
        self.y = TOPO;
    }

    fn capitulo(&mut self, t: &str) {
        self.capitulo = t.to_string();
        self.folha();
        self.indice.push((t.to_string(), self.paginas.len()));
        self.escrever(MARGEM as f32, self.y, true, T_TITULO, TINTA, t);
        self.y += 84;
        let y = self.y;
        retangulo(self.img(), MARGEM, y, 130, 6, VERMELHO);
        self.y += 34;
    }

    /// Vira a folha se faltar espaço para `altura`.
    fn caber(&mut self, altura: i32) {
        if self.y + altura > FUNDO {
            self.folha();
        }
    }

    fn subtitulo(&mut self, t: &str) {
        // Nunca sozinho no pé da folha: leva junto o parágrafo de depois.
        self.caber(72 + LINHA * 4);
        if self.y > TOPO {
            self.y += 8;
        }
        self.escrever(MARGEM as f32, self.y, true, T_SUB, VERMELHO, t);
        self.y += 64;
    }

    fn linhas(&mut self, x: f32, linhas: &[Vec<(bool, &str)>]) {
        let espaco = self.fontes.largura(false, T_CORPO, " ");
        for linha in linhas {
            let mut pen = x;
            for &(b, p) in linha {
                let cor = if b { TINTA } else { CORPO };
                pen += self.escrever(pen, self.y, b, T_CORPO, cor, p) + espaco;
            }
            self.y += LINHA;
        }
    }

    fn paragrafo(&mut self, t: &str) {
        let palavras: Vec<_> = t.split_whitespace().map(|p| (false, p)).collect();
        let linhas = self.fontes.quebrar(&palavras, LARGURA);
        self.caber(linhas.len() as i32 * LINHA);
        self.linhas(MARGEM as f32, &linhas);
        self.y += 18;
    }

    fn itens(&mut self, itens: &[&str]) {
        const RECUO: f32 = 40.0;
        for it in itens {
            let (forte, resto) = termo(it).unwrap_or(("", it));
            let forte = if forte.is_empty() {
                String::new()
            } else {
                format!("{forte}:")
            };
            let palavras: Vec<_> = (forte.split_whitespace().map(|p| (true, p)))
                .chain(resto.split_whitespace().map(|p| (false, p)))
                .collect();
            let linhas = self.fontes.quebrar(&palavras, LARGURA - RECUO);
            self.caber(linhas.len() as i32 * LINHA);
            let y = self.y;
            retangulo(self.img(), MARGEM, y + 18, 14, 14, VERMELHO);
            self.linhas(MARGEM as f32 + RECUO, &linhas);
            self.y += 12;
        }
        self.y += 8;
    }

    /// O índice, com o número da página à direita.
    fn sumario(&mut self, capitulos: &[(String, usize)]) {
        for (t, n) in capitulos {
            self.caber(LINHA);
            self.escrever(MARGEM as f32, self.y, false, T_CORPO, CORPO, t);
            let n = n.to_string();
            let x = W as f32 - MARGEM as f32 - self.fontes.largura(true, T_CORPO, &n);
            self.escrever(x, self.y, true, T_CORPO, TINTA, &n);
            let y = self.y;
            retangulo(self.img(), MARGEM, y + 56, LARGURA as i32, 1, FILETE);
            self.y += 66;
        }
    }

    /// Uma captura de tela com legenda. Ocupa o que sobra da folha; se
    /// sobrar pouco, vai para uma folha só dela.
    fn figura(&mut self, arquivo: &Path, legenda: &str) {
        const LEGENDA: i32 = 70;
        let shot = image::open(arquivo)
            .unwrap_or_else(|e| panic!("captura {}: {e}", arquivo.display()))
            .to_rgb8();
        let shot = recortar_bordas(shot);
        self.caber(500 + LEGENDA);
        self.y += 8;
        let alt = (FUNDO - self.y - LEGENDA) as f32;
        let k = (LARGURA / shot.width() as f32).min(alt / shot.height() as f32);
        let (nw, nh) = (
            (shot.width() as f32 * k) as u32,
            (shot.height() as f32 * k) as u32,
        );
        let red = imageops::resize(&shot, nw, nh, FilterType::Lanczos3);
        let (x, y) = ((W - nw) as i32 / 2, self.y);
        // Moldura: uma borda escura de 4 px, como uma foto impressa.
        let (mw, mh) = (nw as i32 + 8, nh as i32 + 8);
        retangulo(self.img(), x - 4, y - 4, mw, mh, PRETO);
        imageops::overlay(self.img(), &red, x as i64, y as i64);
        self.y += nh as i32 + 18;
        let w = self.fontes.largura(false, T_LEGENDA, legenda);
        let x = (W as f32 - w) / 2.0;
        self.escrever(x, self.y, false, T_LEGENDA, CINZA, legenda);
        self.y += LEGENDA - 10;
    }
}

/// Tira as faixas pretas das bordas da captura (o tubo vem rodeado de
/// preto quando a janela da captura é mais larga que o gabinete).
fn recortar_bordas(img: RgbImage) -> RgbImage {
    let (w, h) = img.dimensions();
    let escuro = |x: u32, y: u32| {
        let p = img.get_pixel(x, y);
        p[0] < 6 && p[1] < 6 && p[2] < 6
    };
    let col_preta = |x: u32| (0..h).step_by(4).all(|y| escuro(x, y));
    let (mut x0, mut x1) = (0, w);
    while x0 < w / 3 && col_preta(x0) {
        x0 += 1;
    }
    while x1 > w * 2 / 3 && col_preta(x1 - 1) {
        x1 -= 1;
    }
    imageops::crop_imm(&img, x0, 0, x1 - x0, h).to_image()
}

fn jpeg(img: &RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 80)
        .encode_image(img)
        .expect("jpeg");
    out
}

/// Um PDF mínimo: uma imagem JPEG de página inteira por página.
fn escrever_pdf(paginas: &[Vec<u8>]) -> Vec<u8> {
    let (pw, ph) = (W / 2, H / 2);
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<usize> = Vec::new();
    let n = paginas.len();
    let mut obj = |out: &mut Vec<u8>, corpo: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(corpo);
        out.extend_from_slice(b"\nendobj\n");
    };
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    let kids: String = (0..n).map(|i| format!("{} 0 R ", 3 + i * 3)).collect();
    obj(
        &mut out,
        format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>").as_bytes(),
    );
    for (i, jpg) in paginas.iter().enumerate() {
        let base = 3 + i * 3;
        obj(
            &mut out,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw} {ph}] /Resources << /XObject << /Im0 {} 0 R >> >> /Contents {} 0 R >>",
                base + 2,
                base + 1
            )
            .as_bytes(),
        );
        let conteudo = format!("q {pw} 0 0 {ph} 0 0 cm /Im0 Do Q");
        obj(
            &mut out,
            format!(
                "<< /Length {} >>\nstream\n{conteudo}\nendstream",
                conteudo.len()
            )
            .as_bytes(),
        );
        let mut img = format!(
            "<< /Type /XObject /Subtype /Image /Width {W} /Height {H} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            jpg.len()
        )
        .into_bytes();
        img.extend_from_slice(jpg);
        img.extend_from_slice(b"\nendstream");
        obj(&mut out, &img);
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn capa(logo: &Path, fontes: &Fontes) -> RgbImage {
    let mut img = RgbImage::from_pixel(W, H, PRETO);
    let logo = image::open(logo).expect("logo").to_rgba8();
    let k = (760.0 / logo.width() as f32).min(520.0 / logo.height() as f32);
    let (lw, lh) = (
        (logo.width() as f32 * k) as u32,
        (logo.height() as f32 * k) as u32,
    );
    let logo = imageops::resize(&logo, lw, lh, FilterType::Lanczos3);
    // A logo sobre o preto (alfa), com o título embaixo, tudo no meio.
    let (ox, oy) = ((W - lw) / 2, (H - lh - 330) / 2);
    for (x, y, p) in logo.enumerate_pixels() {
        let a = p[3] as f32 / 255.0;
        let dst = img.get_pixel_mut(ox + x, oy + y);
        for c in 0..3 {
            dst[c] = (p[c] as f32 * a + dst[c] as f32 * (1.0 - a)) as u8;
        }
    }
    let y = (oy + lh) as i32;
    // O filete vermelho da marca.
    retangulo(&mut img, W as i32 / 2 - 70, y + 60, 140, 6, VERMELHO);
    let mut centro = |y: i32, b: bool, tam: f32, cor: Rgb<u8>, s: &str| {
        let x = (W as f32 - fontes.largura(b, tam, s)) / 2.0;
        fontes.escrever(&mut img, x, y, b, tam, cor, s);
    };
    centro(y + 110, true, 96.0, PAPEL, "Manual do console");
    let versao = format!("versão {}", env!("CARGO_PKG_VERSION"));
    centro(y + 250, false, T_CORPO, CINZA, &versao);
    img
}

/// O manual inteiro. O índice precisa das páginas dos capítulos, que só se
/// sabem depois de montar: `main` monta duas vezes.
fn montar(raiz: &Path, sumario: &[(String, usize)]) -> Manual {
    let shots = raiz.join("packaging/manual-console/shots");
    let shot = |n: &str| shots.join(n);
    let fontes = Fontes::abrir();
    let capa = capa(&raiz.join("crates/app/assets/console_logo.png"), &fontes);
    let mut p = Manual::novo(capa, fontes);

    // Bem-vindo e índice.
    p.capitulo("Bem-vindo");
    p.paragrafo(
        "O PolyStnX é um console de PlayStation inteiro dentro do seu computador: uma TV de tubo, um console com tampa e botões, uma estante de discos e o acessório de cheats de antigamente. Este manual mostra como usar cada parte.",
    );
    p.figura(
        &shot("inicio.png"),
        "A tela inicial: a TV no \"AV 1\", a estante e o manual do console no painel.",
    );
    p.capitulo("Neste manual");
    p.sumario(sumario);

    // Primeiros passos.
    p.capitulo("Primeiros passos");
    p.paragrafo(
        "O app guarda tudo numa pasta própria: no macOS, ~/Library/Application Support/PolystnX; no Linux, ~/.local/share/PolystnX; no Windows, a pasta do próprio programa. Ela nasce sozinha na primeira abertura, com estas subpastas:",
    );
    p.itens(&[
        "bios/ - a BIOS do console (SCPH*.BIN). O app nunca a baixa: você coloca o arquivo aqui.",
        "roms/ - seus jogos: .chd, .m3u (vários discos) ou .poly (o jogo inteiro num arquivo).",
        "core/ - o núcleo PCSX Rearmed, que emula o PlayStation.",
        "memcards/ - os memory cards (.mcr), um arquivo por card.",
        "saves/ e notes/ - estados salvos, tempo de jogo, notas e prints por jogo.",
        "assets/ - capas, discos, contracapas, logos e manuais em PDF (opcional).",
    ]);
    p.subtitulo("Em quatro passos");
    p.itens(&[
        "Na tela inicial, clique em \"Baixar núcleo\". O app confere o arquivo antes de instalar.",
        "Coloque sua BIOS em bios/. Em Configurações > BIOS você escolhe qual usar.",
        "Coloque seus discos em roms/.",
        "Clique em \"Estante de games\" e escolha um jogo.",
    ]);
    p.paragrafo(
        "O núcleo e a BIOS não vêm no pacote: o núcleo é de outro projeto (GPL) e a BIOS é propriedade da Sony. Use discos e BIOS que você tem direito de usar.",
    );

    // A estante.
    p.capitulo("A estante");
    p.paragrafo(
        "Cada disco de roms/ vira uma caixa na estante. O app identifica o jogo pelo serial do disco e mostra o nome, o ano e a editora que conhece; instalado o DAT No-Intro (Configurações > Sistema), usa o nome oficial.",
    );
    p.itens(&[
        "Clique numa caixa para escolher e em \"Jogar\", abaixo da logo, para ligar. No controle: o d-pad anda, A joga, X marca favorito, Y abre o álbum, SELECT o histórico e START as configurações.",
        "O painel ao lado mostra as informações e a nota do jogo, e deixa marcar favoritos. Os favoritos ficam numa faixa no alto. O álbum reúne os prints de todos os jogos, e o móvel muda em Configurações > Estante.",
        "\"Atualizar\" relê a pasta roms/. \"Histórico\" lista os jogos mais jogados. \"Sugestão\", que se liga em Configurações > Estante, sorteia um jogo para hoje.",
    ]);
    p.subtitulo("Arte e CD genérico");
    p.paragrafo(
        "Se você colocar arte em assets/ (cover, disc, backcover, logo, com o mesmo nome do jogo), ela aparece na estante e no painel. Sem arte, o jogo ganha um CD-R de prata numa caixa de CD transparente, com o nome e o ano escritos à caneta - sempre do mesmo jeito para o mesmo jogo.",
    );
    p.subtitulo("Um arquivo por jogo: .poly");
    p.paragrafo(
        "\"Criar .poly\", no painel, junta num arquivo só os discos, a arte, o manual e as infos do jogo. O original não é apagado: vai para backup/roms/, na pasta do app. Saves e notas continuam valendo.",
    );
    p.figura(
        &shot("estante-cd.png"),
        "A estante: os jogos com capa e, sem arte, o CD com o nome à caneta.",
    );

    // Ligando o console.
    p.capitulo("Ligando o console");
    p.paragrafo(
        "Ao escolher um jogo, o disco entra no console. Como no aparelho de verdade, ele só liga quando você aperta o botão POWER do painel. Daí em diante:",
    );
    p.itens(&[
        "POWER liga e desliga o console. Desligado, o jogo fica onde estava; ligando de novo, ele continua.",
        "OPEN/CLOSE abre a tampa: o jogo vê a bandeja abrir. Com o console desligado, serve para ejetar o disco e voltar à estante.",
        "RESET reinicia o jogo.",
        "O slot de memory card abre a biblioteca de cards: crie, encaixe, renomeie ou apague. Os saves do jogo ficam no card encaixado.",
    ]);
    p.subtitulo("A pausa");
    p.paragrafo(
        "No controle, segure Select + Start por um segundo: o Menu do jogo faz tudo o que o mouse faz no painel e no console, de ligar a salvar estados. Cada jogo tem 15 páginas de notas e prints; os fixados aparecem no painel, com setas.",
    );
    p.paragrafo("Se você minimizar a janela durante o jogo, ele pausa sozinho e espera a volta.");

    // A TV.
    p.capitulo("A TV");
    p.paragrafo(
        "O jogo aparece numa TV de tubo, com a marca PolyStnX embaixo e os botões físicos na bandeja: VOL -, VOL +, MENU e POWER, com os cabos amarelo, branco e vermelho ligados no AV 1. Eles funcionam em qualquer tela, com o mouse ou, na tela inicial, com o controle.",
    );
    p.itens(&[
        "POWER liga e desliga o tubo. Ao desligar, a imagem é esmagada numa linha clara, a linha vira um ponto e o ponto some devagar, como nas TVs de tubo do fim dos anos 90. Ao ligar, o tubo fica escuro por um instante e a imagem sobe do preto. Desligada, a TV não mostra nem toca nada, mas o jogo segue rodando.",
        "VOL - e VOL + ajustam o volume (0 a 16), com as barrinhas verdes na tela.",
        "MENU abre o menu de imagem: BRILHO, CONTRASTE, COR e NITIDEZ. Cada toque em MENU passa para o próximo item; VOL - e VOL + ajustam; depois do último ele fecha.",
    ]);
    p.paragrafo(
        "O volume e a imagem ficam guardados para a próxima vez. Em Configurações > Imagem e som você ajusta os mesmos valores. O 50 é o ponto neutro da imagem.",
    );
    p.figura(
        &shot("tv-menu.png"),
        "O menu de imagem e o volume na TV, com os botões da bandeja.",
    );

    // Cheater Fish.
    p.capitulo("Cheater Fish");
    p.paragrafo(
        "O Cheater Fish é o acessório de cheats: um peixe de óculos que liga antes do jogo, como os cartuchos de trapaça dos anos 90. Ao ligar o console, aparece o carregamento e, direto, a lista dos cheats daquele jogo, ou um aviso se não houver nenhum.",
    );
    p.figura(
        &shot("peixe-carregando.png"),
        "O carregamento do Cheater Fish.",
    );
    p.itens(&[
        "Cima/baixo rolam a lista; A (ou o clique) liga e desliga o cheat marcado - a caixinha fica verde.",
        "\"Start Game\" (ou B) começa o jogo com os cheats que ficaram ligados.",
        "As escolhas ficam guardadas por jogo. Para mudar os cheats, desligue o console e ligue de novo: o Cheater Fish aparece outra vez.",
    ]);
    p.paragrafo(
        "O Cheater Fish aparece toda vez que você liga o console. Dá para desligá-lo em Configurações > Jogo.",
    );
    p.figura(&shot("peixe-lista.png"), "A lista de cheats do jogo.");

    // Controles.
    p.capitulo("Controles");
    p.paragrafo(
        "O app foi pensado para jogar só com o controle, inclusive no Steam Deck. O controle é o DualShock: os botões do seu gamepad viram os do PlayStation.",
    );
    p.itens(&[
        "Menus e estante: o d-pad ou o analógico esquerdo anda, A confirma, B volta.",
        "Tela inicial: o d-pad passeia pelos botões do painel e da TV, com um anel no foco. A abre a estante e START abre as configurações.",
        "Dentro do jogo: o jogo é dono de todos os botões. Segure Select + Start para abrir o Menu do jogo; é por ele também que se liga o console.",
        "LB/RB trocam de seção nas Configurações. Para escrever, aparece um teclado na tela.",
        "Teclado e mouse também funcionam; os atalhos de teclado do jogo se mudam em Configurações > Controles.",
    ]);
    p.paragrafo(
        "Configurações > Controles mostra o controle desenhado, para o teclado, o controle 1 e o controle 2. Escolha um botão e aperte o novo, ou configure tudo em sequência. Trocar um botão que já era de outra ação troca os dois.",
    );
    p.paragrafo(
        "O botão ANALOG do console liga o modo analógico e a vibração de uma vez, como o do DualShock: o LED vermelho vira verde.",
    );

    // Configurações.
    p.capitulo("Configurações");
    p.paragrafo(
        "As configurações têm seis seções, no painel à direita; o clique troca de seção, ou LB/RB no controle. Tudo é gravado na hora, não há botão de aplicar.",
    );
    p.itens(&[
        "Controles - o mapa do teclado e dos dois controles, com teste ao vivo.",
        "Jogo - liga e desliga o Cheater Fish.",
        "Imagem e som - tela cheia, silenciar o jogo, volume e imagem da TV, som pelo alto-falante da TV, chiado do flyback e burn-in.",
        "Estante - tema do móvel (madeira, metal, rack de som, quarto anos 90, fliperama ou console PS1), a sugestão da noite e renomear os discos para o padrão No-Intro.",
        "Sistema - baixar e atualizar o núcleo, checar atualizações do app ao abrir, idioma (português ou inglês).",
        "BIOS - a BIOS usada (uma linha por arquivo de bios/).",
    ]);
    p.figura(&shot("config-imagem.png"), "Configurações > Imagem e som.");

    // Memory cards.
    p.capitulo("Memory cards");
    p.paragrafo(
        "Um card é um arquivo .mcr de 128 KB em memcards/. O app nunca grava por cima de um card que não conseguiu ler, e renomear um card nunca apaga outro. Faça cópia dos seus .mcr: é onde moram os seus saves.",
    );

    // Quando algo não funciona.
    p.capitulo("Quando algo não funciona");
    p.itens(&[
        "\"Para jogar é necessário baixar o núcleo\" - clique em \"Baixar núcleo\" na tela inicial ou em Configurações > Sistema.",
        "O jogo não abre - confira se o disco ainda está em roms/ com o mesmo nome (use \"Atualizar\" na estante se você o moveu) e se há uma BIOS em bios/.",
        "Sem som - veja o volume da TV (VOL +), se a TV está ligada e se \"Silenciar o jogo\" está desligado.",
        "A imagem está escura ou lavada - o menu de imagem (MENU) tem brilho, contraste, cor e nitidez; 50 é o neutro.",
        "O jogo ficou lento - feche outros programas; o app mostra o aviso \"sem aceleração de GPU\" quando o vídeo cai para software.",
        "O app fechou - o motivo fica no arquivo crash.log da pasta do app e nos logs de config/logs.",
    ]);
    p.paragrafo(
        "Os logs ficam em config/logs, um por abertura. Ao reportar um problema, anexe o mais recente.",
    );

    // Contracapa.
    p.capitulo("Sobre");
    p.paragrafo(
        "PolyStnX é software livre, sob a licença MIT. O núcleo PCSX Rearmed (GPL) e a BIOS do console não fazem parte do pacote; os cheats embutidos vêm do banco do libretro (CC BY-SA 4.0). Detalhes em THIRD-PARTY-NOTICES.md.",
    );
    p.paragrafo(&format!(
        "Versão {} - github.com/ticianocorral/PolystnX",
        env!("CARGO_PKG_VERSION")
    ));
    p
}

fn main() -> anyhow::Result<()> {
    let raiz = PathBuf::from(".");
    let saida = raiz.join("crates/app/assets/console-manual-pt.pdf");
    // Capítulos do índice: todos menos as boas-vindas e o próprio índice. A
    // primeira montagem usa títulos vazios só para reservar as linhas.
    let vazio = vec![(String::new(), 0); CAPITULOS];
    let indice = |m: &Manual| m.indice.iter().skip(2).cloned().collect::<Vec<_>>();
    let sumario = indice(&montar(&raiz, &vazio));
    let manual = montar(&raiz, &sumario);
    anyhow::ensure!(
        sumario.len() == CAPITULOS && indice(&manual) == sumario,
        "o índice não bate: ajuste CAPITULOS para {}",
        sumario.len()
    );
    let paginas = manual.paginas;

    let jpgs: Vec<Vec<u8>> = paginas.iter().map(jpeg).collect();
    let pdf = escrever_pdf(&jpgs);
    std::fs::write(&saida, &pdf)?;
    println!(
        "{} páginas, {} KB → {}",
        jpgs.len(),
        pdf.len() / 1024,
        saida.display()
    );
    // Prévias das páginas para conferir (fora do repositório).
    if let Some(dir) = std::env::args().nth(1) {
        std::fs::create_dir_all(&dir)?;
        for (i, pg) in paginas.iter().enumerate() {
            pg.save(Path::new(&dir).join(format!("pagina-{:02}.png", i + 1)))?;
        }
    }
    Ok(())
}
