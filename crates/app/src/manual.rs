//! Os manuais em `assets/manual/`, com o nome da rom: um PDF (`<rom>.pdf`),
//! uma pasta com uma imagem por página (`<rom>/001.jpg`, `002.jpg`...) ou uma
//! imagem só (`<rom>.jpg`). Abrem no tubo da estante, página a página. O
//! mesmo leitor do SixteeN.
//!
//! O PDF é desenhado pelo **pdfium**, que vai junto nos pacotes do app. Sem
//! a biblioteca dele, o módulo extrai de cada página a **maior imagem**
//! embutida: JPEG (`DCTDecode`) ou bitmap comprimido (`FlateDecode`,
//! DeviceRGB/DeviceGray 8bpc). Nesse caso, página de texto ou em JPEG 2000
//! não tem visual, e o leitor mostra "página não disponível".

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, Context, Result};
use lopdf::{Document as PdfDocument, Object, Stream};
use pdfium_render::prelude::*;

/// Roda `f` com o pdfium. `None` = a biblioteca não está em lugar nenhum, e
/// as funções caem no extrator de imagens embutidas (lopdf).
fn with_pdfium<T>(f: impl FnOnce(&Pdfium) -> T) -> Option<T> {
    // O pdfium não é thread-safe e o crate só deixa ligar a biblioteca uma
    // vez por processo. A trava guarda se ela foi ligada e põe os workers
    // (capas e leitor) em fila.
    static READY: Mutex<Option<bool>> = Mutex::new(None);
    let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
    // Já ligada, o `default` só devolve um acesso a ela.
    ready
        .get_or_insert_with(bind_pdfium)
        .then(|| f(&Pdfium::default()))
}

/// Onde a biblioteca pode estar: dentro do pacote (`Frameworks/` no `.app`,
/// ao lado do executável nos outros) ou em `lib/` na raiz do app.
fn pdfium_dirs(exe: Option<&Path>, root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = exe.and_then(Path::parent) {
        dirs.push(dir.join("../Frameworks"));
        dirs.push(dir.to_path_buf());
    }
    dirs.push(root.join("lib"));
    dirs
}

fn bind_pdfium() -> bool {
    let exe = std::env::current_exe().ok();
    let bound = pdfium_dirs(exe.as_deref(), &crate::dirs::app_root())
        .iter()
        .map(Pdfium::pdfium_platform_library_name_at_path)
        .filter(|lib| lib.is_file())
        .find_map(|lib| {
            Pdfium::bind_to_library(&lib)
                .map_err(|e| log::warn!("pdfium {}: {e:?}", lib.display()))
                .ok()
        })
        .or_else(|| Pdfium::bind_to_system_library().ok());
    match bound {
        Some(b) => {
            Pdfium::new(b);
            true
        }
        None => {
            log::info!("sem pdfium: manuais só pelas imagens embutidas");
            false
        }
    }
}

/// Decodificado para o leitor: RGBA + dimensões (já reduzido para caber).
pub struct PageImage {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Worker → estante: a contagem de páginas ao abrir e cada página
/// renderizada sob demanda (`w == 0` = página sem imagem embutida).
pub enum ManualEv {
    Ready {
        sha1: String,
        pages: usize,
    },
    Page {
        sha1: String,
        page: usize,
        w: u32,
        h: u32,
        rgba: Vec<u8>,
    },
}

const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "bmp"];

fn is_page_image(p: &Path) -> bool {
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(is_page_name)
}

/// Um nome de arquivo que é página de manual: imagem e não oculto (`._x.jpg`
/// é lixo do macOS). Também vale para nomes de dentro de um `.poly`.
pub fn is_page_name(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    !base.starts_with('.')
        && base
            .rsplit_once('.')
            .is_some_and(|(_, e)| IMAGE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Ordenação natural: blocos de dígitos comparam como número (`2` < `10`).
fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let lower = s.to_lowercase();
    let mut chars = lower.chars().peekable();
    let mut out = Vec::new();
    while let Some(&c) = chars.peek() {
        let digit = c.is_ascii_digit();
        let mut run = String::new();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() != digit {
                break;
            }
            run.push(c);
            chars.next();
        }
        if digit {
            out.push((0, run.parse().unwrap_or(u64::MAX), run));
        } else {
            out.push((1, 0, run));
        }
    }
    out
}

fn page_key(p: &Path) -> Vec<(u8, u64, String)> {
    natural_key(p.file_name().and_then(|n| n.to_str()).unwrap_or(""))
}

/// Manual em imagens: uma pasta com uma imagem por página (`001.jpg`,
/// `002.jpg`...; JPEG, PNG ou BMP, em ordem natural) ou um arquivo de
/// imagem só (manual de uma página). `None` = `path` é um PDF (ou não é
/// manual em imagens).
pub fn image_pages(path: &Path) -> Option<Vec<PathBuf>> {
    // Dentro de um `.poly`: `x.poly/manual` (pasta) ou `x.poly/manual.jpg`.
    if let Some((file, name)) = crate::poly::split(path) {
        if is_page_name(&name) {
            return Some(vec![path.to_path_buf()]);
        }
        let mut pages = crate::poly::pages(&file, &name);
        pages.sort_by_key(|p| page_key(p));
        return (!pages.is_empty()).then_some(pages);
    }
    if path.is_dir() {
        let mut pages: Vec<PathBuf> = std::fs::read_dir(path)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && is_page_image(p))
            .collect();
        pages.sort_by_key(|p| page_key(p));
        Some(pages)
    } else if path.is_file() && is_page_image(path) {
        Some(vec![path.to_path_buf()])
    } else {
        None
    }
}

/// Quantas páginas o manual em `path` tem (PDF, pasta de imagens ou imagem).
pub fn page_count(path: &Path) -> Result<usize> {
    if let Some(pages) = image_pages(path) {
        return Ok(pages.len());
    }
    let bytes = crate::poly::read(path).with_context(|| format!("lendo {}", path.display()))?;
    if let Some(n) = with_pdfium(|pdf| {
        pdf.load_pdf_from_byte_slice(&bytes, None)
            .map(|doc| doc.pages().len() as usize)
    }) {
        return n.map_err(|e| anyhow!("pdf: {e}"));
    }
    let doc = PdfDocument::load_mem(&bytes).map_err(|e| anyhow!("pdf: {e}"))?;
    Ok(doc.get_pages().len())
}

/// A imagem da página `page` (1-based), reduzida para caber em `max` px.
/// `None` = página sem imagem embutida (ou ilegível) — o leitor trata como
/// "página não disponível", não como erro.
pub fn render_page(path: &Path, page: usize, max: u32) -> Result<Option<PageImage>> {
    if let Some(pages) = image_pages(path) {
        let Some(file) = pages.get(page.saturating_sub(1)) else {
            return Ok(None);
        };
        let bytes = crate::poly::read(file).with_context(|| format!("lendo {}", file.display()))?;
        let img = crate::imgutil::decode_limited(&bytes, crate::imgutil::ART_MAX_SIDE)
            .context("decodificando a página")?;
        // Só reduz: página menor que o teto fica como está.
        let img = if img.width() > max || img.height() > max {
            img.thumbnail(max, max)
        } else {
            img
        }
        .to_rgba8();
        return Ok(Some(PageImage {
            w: img.width(),
            h: img.height(),
            rgba: img.into_raw(),
        }));
    }
    let bytes = crate::poly::read(path).with_context(|| format!("lendo {}", path.display()))?;
    let rendered = with_pdfium(|pdf| {
        let doc = pdf
            .load_pdf_from_byte_slice(&bytes, None)
            .map_err(|e| anyhow!("pdf: {e}"))?;
        // Página fora do intervalo = "sem página" (o contrato do leitor),
        // não um erro.
        let page = match doc.pages().get(page.saturating_sub(1) as i32) {
            Ok(p) => p,
            Err(_) => return Ok(None),
        };
        // Amplia até `max`: o tamanho da página vem em pontos, e a de um
        // manual escaneado pode ter 170 com uma imagem de 1500 px dentro.
        let cfg = PdfRenderConfig::new()
            .set_target_width(max as i32)
            .set_maximum_height(max as i32);
        let bitmap = page
            .render_with_config(&cfg)
            .map_err(|e| anyhow!("pdf: {e}"))?;
        let rgba = bitmap
            .as_image()
            .map_err(|e| anyhow!("pdf: {e}"))?
            .to_rgba8();
        Ok::<_, anyhow::Error>(Some(PageImage {
            w: rgba.width(),
            h: rgba.height(),
            rgba: rgba.into_raw(),
        }))
    });
    if let Some(result) = rendered {
        return result;
    }
    let doc = PdfDocument::load_mem(&bytes).map_err(|e| anyhow!("pdf: {e}"))?;
    let pages = doc.get_pages();
    let Some((&num, &page_id)) = pages.iter().nth(page.saturating_sub(1)) else {
        return Ok(None);
    };
    let _ = num;
    let Some((w, h, bytes)) = largest_page_image(&doc, page_id) else {
        return Ok(None);
    };
    let img = crate::imgutil::decode_limited(&bytes, crate::imgutil::ART_MAX_SIDE)
        .ok()
        .or_else(|| raw_to_image(w, h, &bytes))
        .context("decodificando a imagem da página")?;
    let img = img.thumbnail(max, max).to_rgba8();
    Ok(Some(PageImage {
        w: img.width(),
        h: img.height(),
        rgba: img.into_raw(),
    }))
}

/// A maior imagem embutida da página — o scan em si. `(w, h, bytes crus)`,
/// onde `bytes` é um JPEG quando o filtro é `DCTDecode` (o `image` resolve)
/// e samples crus 8bpc quando `FlateDecode` (o `raw_to_image` reconstrói).
fn largest_page_image(doc: &PdfDocument, page_id: lopdf::ObjectId) -> Option<(i64, i64, Vec<u8>)> {
    // A /Resources pode estar HERDADA do nó /Pages pai (padrão em PDFs de
    // scanner) — sobe a árvore procurando; e as imagens costumam morar
    // todas num dicionário compartilhado, com o content stream da página
    // escolhendo a sua (`/Im0 Do`). Só cai no "maior do dicionário" quando
    // o content não nomeia nada.
    let resources = page_resources(doc, page_id)?;
    let xobjects = get_resolve(doc, &resources, b"XObject")?;
    let Object::Dictionary(xdict) = &xobjects else {
        return None;
    };
    let invoked = content_image_names(doc, page_id);

    let mut best: Option<(i64, i64, Vec<u8>)> = None;
    for (name, obj) in xdict.iter() {
        if !invoked.is_empty() && !invoked.contains(&name.to_vec()) {
            continue;
        }
        let Some(obj) = resolve(doc, obj) else {
            continue;
        };
        let Ok(stream) = obj.as_stream() else {
            continue;
        };
        let dict_obj = Object::Dictionary(stream.dict.clone());
        if get_resolve(doc, &dict_obj, b"Subtype")
            .and_then(|o| o.as_name().ok().map(|n| n.to_vec()))
            .as_deref()
            != Some(b"Image".as_slice())
        {
            continue;
        }
        let Some(w) = get_resolve(doc, &dict_obj, b"Width").and_then(|o| int_of(&o)) else {
            continue;
        };
        let Some(h) = get_resolve(doc, &dict_obj, b"Height").and_then(|o| int_of(&o)) else {
            continue;
        };
        // Dimensões vêm do PDF (arquivo de fora): fora de 1..=ART_MAX_SIDE a
        // imagem nem entra — e `w * h` abaixo nunca estoura.
        let side = i64::from(crate::imgutil::ART_MAX_SIDE);
        if w <= 0 || h <= 0 || w > side || h > side {
            continue;
        }
        let Some(data) = stream_data(doc, stream) else {
            continue;
        };
        let better = match &best {
            Some((bw, bh, _)) => w * h > bw * bh,
            None => true,
        };
        if better {
            best = Some((w, h, data));
        }
    }
    best
}

/// A /Resources da página, subindo a árvore /Parent quando herdada.
fn page_resources(doc: &PdfDocument, page_id: lopdf::ObjectId) -> Option<Object> {
    let mut cur = doc.get_object(page_id).ok()?.clone();
    for _ in 0..16 {
        if let Some(res) = get_resolve(doc, &cur, b"Resources") {
            return Some(res);
        }
        cur = get_resolve(doc, &cur, b"Parent")?;
    }
    None
}

/// Os nomes de XObject que o content da página desenha (`/Nome Do`), em
/// ordem — é o que diz qual imagem é a PÁGINA quando o dicionário de
/// recursos é compartilhado por todas.
fn content_image_names(doc: &PdfDocument, page_id: lopdf::ObjectId) -> Vec<Vec<u8>> {
    // lopdf devolve a LISTA de content streams da página — concatena os
    // decodificados e procura os operadores `Do`.
    let contents = doc.get_page_contents(page_id);
    let mut contents_all = Vec::new();
    for (num, gen) in contents {
        let Ok(obj) = doc.get_object((num, gen)) else {
            continue;
        };
        let Ok(stream) = obj.as_stream() else {
            continue;
        };
        if let Some(data) = stream_data(doc, stream) {
            contents_all.extend(data);
        }
    }
    let contents = contents_all;
    let mut names = Vec::new();
    let mut i = 0;
    while i + 4 <= contents.len() {
        if contents[i] == b'/' {
            // nome = '/' + token até espaço; procura o operador `Do` depois.
            let name_start = i + 1;
            let mut j = name_start;
            while j < contents.len() && !contents[j].is_ascii_whitespace() {
                j += 1;
            }
            let mut k = j;
            while k < contents.len() && contents[k].is_ascii_whitespace() {
                k += 1;
            }
            if contents.len() >= k + 2 && &contents[k..k + 2] == b"Do" {
                names.push(contents[name_start..j].to_vec());
                i = k + 2;
                continue;
            }
        }
        i += 1;
    }
    names
}

/// Os bytes decodificados da stream como o `image` os entende: JPEG
/// (`DCTDecode`) passa cru (o filtro não descomprime — é o JPEG em si);
/// `FlateDecode` descomprime; sem filtro, cru.
fn stream_data(doc: &PdfDocument, stream: &Stream) -> Option<Vec<u8>> {
    let filter_obj = get_resolve(doc, &Object::Dictionary(stream.dict.clone()), b"Filter");
    let filters: Vec<Vec<u8>> = match filter_obj {
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(a)) => a
            .iter()
            .filter_map(|o| o.as_name().ok().map(|n| n.to_vec()))
            .collect(),
        _ => Vec::new(),
    };

    // Todos os filtros são aplicados em ordem — só o caminho de um filtro
    // é suportado (scans usam exatamente um).
    if let [f] = filters.as_slice() {
        if f.as_slice() == b"FlateDecode" {
            // Descomprimir na mão (e não `Stream::decompress`) para poder
            // limitar a expansão: um stream de KBs pode descrever GBs de
            // samples (zip bomb de PDF) e estourar a RAM. 96 MB cobre
            // qualquer página de revista escaneada com folga.
            use std::io::Read;
            const MAX_DECOMPRESSED: u64 = 96 * 1024 * 1024;
            let mut out = Vec::new();
            let mut zlib =
                flate2::read::ZlibDecoder::new(&stream.content[..]).take(MAX_DECOMPRESSED);
            if zlib.read_to_end(&mut out).is_err() || out.len() as u64 >= MAX_DECOMPRESSED {
                // Raw deflate (sem header zlib) é raríssimo em PDF, mas o
                // fallback é barato; atingir o teto também descarta a stream.
                let mut raw =
                    flate2::read::DeflateDecoder::new(&stream.content[..]).take(MAX_DECOMPRESSED);
                let mut alt = Vec::new();
                if raw.read_to_end(&mut alt).is_ok() && (alt.len() as u64) < MAX_DECOMPRESSED {
                    return Some(alt);
                }
                return None;
            }
            return Some(out);
        }
        if f.as_slice() == b"DCTDecode" {
            return Some(stream.content.clone());
        }
        return None;
    }
    if filters.is_empty() {
        return Some(stream.content.clone());
    }
    None
}

/// Samples crus 8bpc → imagem (o caminho `FlateDecode` sem JPEG).
fn raw_to_image(w: i64, h: i64, samples: &[u8]) -> Option<image::DynamicImage> {
    let (w, h) = (w as u32, h as u32);
    if let Some(rgb) = image::RgbImage::from_raw(w, h, samples.to_vec()) {
        return Some(image::DynamicImage::ImageRgb8(rgb));
    }
    if let Some(gray) = image::GrayImage::from_raw(w, h, samples.to_vec()) {
        return Some(image::DynamicImage::ImageLuma8(gray));
    }
    None
}

fn resolve<'a>(doc: &'a PdfDocument, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => doc.get_object(*id).ok(),
        other => Some(other),
    }
}

/// `dict[key]` resolvidos por referência — o shape do lopdf espalha
/// indireções em todo PDF real.
fn get_resolve<'a>(doc: &'a PdfDocument, obj: &'a Object, key: &[u8]) -> Option<Object> {
    let dict = obj.as_dict().ok()?;
    let found = dict.get(key).ok()?;
    resolve(doc, found).cloned()
}

fn int_of(obj: &Object) -> Option<i64> {
    obj.as_i64().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monta um PDF mínimo de 2 páginas, cada uma com uma imagem RGB 2×2
    /// sem compressão, e confere contagem + extração (o caminho que o
    /// leitor percorre para manuais escaneados, menos o JPEG).
    #[test]
    fn counts_pages_and_extracts_embedded_page_images() {
        // Objetos: 1 catalog, 2 pages, 3/4 page, 5/6 imagem
        let img_bytes = |r: u8, g: u8, b: u8| vec![r, g, b, r, g, b, r, g, b, r, g, b];
        let page_img = |img_ref: u32, content_ref: u32| {
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 2 2] /Resources << /XObject << /Im0 {img_ref} 0 R >> >> /Contents {content_ref} 0 R >>"
            )
        };
        // O conteúdo DESENHA a imagem cobrindo a página inteira — o
        // pdfium (o renderizador atual) compõe a página de verdade.
        let content = |_img_ref: u32| -> Vec<u8> {
            // O operador `Do` usa o NOME no dicionário XObject (`/Im0`),
            // não o número do objeto — pdfium tolera a discrepância (render
            // da página inteira), o caminho lopdf filtra por esse nome.
            let body = "q 2 0 0 2 0 0 cm /Im0 Do Q\n".to_string();
            let mut out = format!("<< /Length {} >>\nstream\n", body.len()).into_bytes();
            out.extend(body.into_bytes());
            out.extend(b"endstream");
            out
        };
        let img_obj = |r: u8, g: u8, b: u8| -> Vec<u8> {
            let mut out = format!(
                "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
                img_bytes(r, g, b).len()
            )
            .into_bytes();
            out.extend(img_bytes(r, g, b));
            out.extend(b"\nendstream");
            out
        };

        let objects: Vec<Vec<u8>> = vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            page_img(5, 7).into_bytes(),
            page_img(6, 8).into_bytes(),
            img_obj(255, 0, 0),
            img_obj(0, 0, 255),
            content(5),
            content(6),
        ];

        // Monta o arquivo com xref correto (binário seguro).
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n", i + 1).into_bytes());
            pdf.extend(body);
            pdf.extend(b"\nendobj\n");
        }
        let xref_at = pdf.len();
        pdf.extend(format!("xref\n0 {}\n", objects.len() + 1).into_bytes());
        pdf.extend(b"0000000000 65535 f \n");
        for off in &offsets {
            pdf.extend(format!("{off:010} 00000 n \n").into_bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n",
                objects.len() + 1,
                xref_at
            )
            .into_bytes(),
        );

        let dir = std::env::temp_dir().join("polystnx-manual-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("manual.pdf");
        std::fs::write(&path, pdf).unwrap();

        assert_eq!(page_count(&path).unwrap(), 2);
        // O renderizador (pdfium) compõe a PÁGINA inteira — com as
        // dimensões dentro do teto pedido, e o limite fora do intervalo
        // continua "sem página", sem erro. (Pixel exato não é assertado:
        // o PDF sintético deste teste existe para o CONTRATO, o visual
        // real é coberto pelo pdfium no app.)
        let p1 = render_page(&path, 1, 2).unwrap().unwrap();
        assert!(p1.w > 0 && p1.w <= 2 && p1.h > 0 && p1.h <= 2);
        assert_eq!(p1.rgba.len(), (p1.w * p1.h * 4) as usize);
        assert!(render_page(&path, 3, 2).unwrap().is_none());
    }

    #[test]
    fn pdfium_is_looked_up_in_the_package_first() {
        let exe = Path::new("/A/PolystnX.app/Contents/MacOS/polystnx");
        let dirs = pdfium_dirs(Some(exe), Path::new("/dados"));
        assert!(dirs[0].ends_with("MacOS/../Frameworks"));
        assert_eq!(dirs[1], exe.parent().unwrap());
        assert_eq!(dirs[2], Path::new("/dados/lib"));
    }

    #[test]
    fn image_folder_pages_in_natural_order_and_render() {
        let dir = std::env::temp_dir().join(format!("polystnx-manual-img-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, w) in [("10.png", 8u32), ("2.png", 4), ("1.png", 2)] {
            image::RgbaImage::new(w, 2).save(dir.join(n)).unwrap();
        }
        std::fs::write(dir.join("._1.png"), b"lixo").unwrap();
        std::fs::write(dir.join("notas.txt"), b"x").unwrap();
        assert_eq!(page_count(&dir).unwrap(), 3);
        let widths: Vec<u32> = (1..=3)
            .map(|p| render_page(&dir, p, 100).unwrap().unwrap().w)
            .collect();
        assert_eq!(widths, [2, 4, 8]);
        assert!(render_page(&dir, 4, 100).unwrap().is_none());
        // Imagem só = manual de uma página.
        assert_eq!(page_count(&dir.join("1.png")).unwrap(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
