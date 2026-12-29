# PolyStnX

O segundo console da família **Retro Xperience** — emuladores-portáteis
onde o console inteiro vive na tela, com **a mesma interface** do
[SNES Xperience](https://github.com/ticianocorral/snes-xperience): gabinete,
tubo CRT, painel de controle, estante, caderno de pausa. Muda o aparelho
dentro da cena: no PSX, a tampa abre, o disco entra com a etiqueta impressa,
os memory cards ocupam os slots — e o Power mostra o boot real da BIOS.
Projeto pessoal, sem fins comerciais.

O manual está no [site](https://ticianocorral.github.io/PolystnX/) e os pacotes
para macOS, Windows e Linux na
[última release](https://github.com/ticianocorral/PolystnX/releases/latest). O
plano original do fork está em
[`docs/plano-psx-xperience.md`](docs/plano-psx-xperience.md).

## Decisões fechadas

- **Núcleo**: PCSX Rearmed via libretro, baixado pelo próprio app (um build fixo,
  conferido por SHA-256). Nunca vem dentro dos pacotes.
- **Disco**: só `.chd` (conversão de cue/bin com `chdman`, fora do app).
  Multi-disco por `.m3u` apontando os CHDs do jogo.
- **Um arquivo por jogo**: o `.poly` junta os discos, a arte, o manual e as
  infos. A estante cria com "Criar .poly", e o comando `poly` (`cargo run
  --release --bin poly`) cria, lista, confere, edita e extrai. O arquivo
  começa com o CHD intacto, então o core o lê direto; só os discos 2 em
  diante vão para `cache/discos/` na hora de jogar. Formato em
  [`crates/domain/src/poly.rs`](crates/domain/src/poly.rs).
- **BIOS**: fornecida por quem roda, em `bios/`, validada por MD5 nas
  Configurações. Nunca distribuída nem baixada pelo app.
- **Memory cards**: biblioteca de cards compartilhados (`.mcr` de 128 KB em
  `memcards/`), dois slots físicos na cena — como o console original. Nunca
  um card por jogo.

## Compilar

Precisa de Rust estável e do SDL3.

```bash
brew install sdl3   # macOS
cargo build && cargo test
```

Sem SDL3 no sistema, compile-o junto (precisa de CMake + toolchain C):

```bash
cargo build --features polystnx-platform/vendored-sdl
```

`emu-run` roda um disco solto sem o resto do app:

```bash
cargo run --bin emu-run -- --core caminho/pcsx_rearmed_libretro.dylib --rom jogo.chd
```

Nenhum core, disco ou BIOS é distribuído com o projeto — ver
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md).
