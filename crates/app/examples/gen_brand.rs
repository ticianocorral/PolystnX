//! Converte o nome "PolystnX" (`crates/app/assets/console_tag.png`) no RGBA
//! cru que a frente da TV embute, em `crates/platform/src/assets`.
//!
//! `cargo run -p polystnx-app --example gen_brand`
//! A largura e a altura impressas são as de `BRAND_LOGO_W` e `BRAND_LOGO_H`.

fn main() -> anyhow::Result<()> {
    let img = image::open("crates/app/assets/console_tag.png")?.to_rgba8();
    std::fs::write(
        "crates/platform/src/assets/brand_polystnx.rgba",
        img.as_raw(),
    )?;
    println!("{} x {}", img.width(), img.height());
    Ok(())
}
