# Avisos de terceiros

Este projeto **não distribui** nenhum core de emulação, ROM, BIOS ou arte. As
notas abaixo se aplicam quando você monta um binário que carrega esses
componentes.

## PCSX Rearmed (core libretro)

O caminho de emulação usa o core `pcsx_rearmed_libretro`
([PCSX Rearmed](https://github.com/libretro/pcsx_rearmed)), licenciado sob
**GPL v3+** (confirme a variante no repositório do core na hora de
publicar). O app **não distribui** o core — baixa-o do buildbot oficial do
libretro pelo próprio menu de configurações; ao publicar um binário que
baixe o core, inclua o texto da GPL junto.

O app também **não distribui BIOS de console** — o arquivo `SCPH*.BIN` é
fornecido por quem roda, em `bios/`, e nunca é baixado nem embarcado.

## Leitura de discos `.chd`

O parsing de CHD é feito em Rust pelo crate
[`chd`](https://crates.io/crates/chd) (MIT/Apache), que puxa
[`flate2`](https://crates.io/crates/flate2) (MIT/Apache) para as compressões
zlib/deflate do formato.

## SDL3 (zlib)

A camada de plataforma usa [SDL3](https://www.libsdl.org/), sob a licença zlib.

## libretro-database — pasta `cht` (Fase 4, revisão)

`crates/domain/src/cheats_data.txt` embute a pasta `cht` inteira do
[`libretro-database`](https://github.com/libretro/libretro-database) pro
PlayStation — `github.com/libretro/libretro-database/tree/master/cht/Sony%20-%20PlayStation`,
gerado por `scripts/gen_cheats_data.py` a partir do commit `ebd0536`
(28/12/2026): ~1600 jogos, com uma lista por região e aparelho.
(O plano, §4.4, citava MIT de memória — o `LICENSE` do
repositório é na verdade **CC BY-SA 4.0**; corrigido aqui.)

Diferente da revisão anterior deste arquivo: desta vez tanto o código de
cada cheat (endereço/valor, fato bruto sem expressão autoral — do jeito
que uma lista de números de telefone não vira obra protegida por estar
arrumada numa tabela) quanto a **descrição** são reproduzidos como estão
na base, sem reescrever — na escala de milhares de linhas, reescrever
cada uma não seria viável nem teria sentido (são rótulos factuais curtos,
não prosa). Por isso `cheats_data.txt` em si é distribuído sob a mesma
licença da base (CC BY-SA 4.0 — o *share-alike* da licença já pede isso
de qualquer coleção derivada; ver `scripts/gen_cheats_data.py` pra como
foi gerado, prova de que não é uma cópia opaca).

> Cheats (códigos e descrições) adaptados de `libretro-database`
> (github.com/libretro/libretro-database), licenciado sob
> [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
> Copyright dos respectivos colaboradores do projeto libretro.
> `crates/domain/src/cheats_data.txt` é distribuído sob os mesmos termos.

## Efeitos sonoros do console (Pixabay)

Os sons de ligar/desligar/resetar (`crates/app/src/sfx/*.wav`, embutidos no
binário) são recortes de efeitos do usuário
[u_fom5qo8e5o](https://pixabay.com/users/u_fom5qo8e5o-48608561/) no Pixabay,
usados sob a [Pixabay Content License](https://pixabay.com/service/license-summary/)
(grátis para uso comercial, sem atribuição exigida — os créditos aqui são por
cortesia):

- "SNES power on" — pixabay.com/sound-effects/film-special-effects-snes-power-on-296158/
- "SNES POwer off" — pixabay.com/sound-effects/film-special-effects-snes-power-off-296155/
- "SNES reset" — pixabay.com/sound-effects/snes-reset-296152/

Os arquivos foram aparados (silêncio inicial removido, fade de ~120 ms no
corte) e convertidos para WAV mono 22 050 Hz; nenhum outro ajuste.

## Beep de ligar (Pixabay)

O `power_on.wav` — o beep de boot do PlayStation, plan revision: "quando
ligar no botão power, o ps1 fazia um beep" — é o efeito
["Playstation turning on"](https://pixabay.com/sound-effects/technology-playstation-turning-on-102458/)
de [freesound_community](https://pixabay.com/users/freesound_community-46691455/)
(áudio original de Caitlin_100 no Freesound), sob a Pixabay Content License.
Aparado para 4,0 s com fade de 150 ms no corte, WAV mono 22 050 Hz.
Os sons de inserir/ejetar cartucho do SNES saíram do app (plan revision:
"remover o som do cartucho... é o som do snes") — as ações de disco tocam
cliques mecânicos sintetizados.



## Marcas

"Super Nintendo", "Super Famicom", "SNES" e o trade dress do console são marcas
da Nintendo. O console na cena é "inspirado em", não uma réplica (plano §7).

## lopdf (crate Rust)

Parser de PDF usado pelo leitor de manuais (`crates/app/src/manual.rs`):
[lopdf](https://github.com/J-F-Liu/lopdf), licenciado sob **MIT** . Só
entra quando o pdfium (abaixo) não está disponível: extrai as imagens
embutidas dos PDFs que o próprio usuário coloca em `assets/manual/`; nenhum
manual de jogo é distribuído com o app.

## pdfium (biblioteca C++)

Desenha as páginas dos manuais em PDF:
[pdfium](https://pdfium.googlesource.com/pdfium/) (BSD-3-Clause e
Apache-2.0), pelo crate
[pdfium-render](https://github.com/ajrcarey/pdfium-render) (MIT/Apache-2.0).
O DMG, o AppImage, o Flatpak e o zip do Windows levam o binário pronto de
[pdfium-binaries](https://github.com/bblanchon/pdfium-binaries), conferido
por SHA-256 (`packaging/fetch-pdfium.sh`), com a licença em
`pdfium-LICENSE.txt`.

## Sons de foley (power/reset — Pixabay; cd_seek — YouTube; beep de boot — Pixabay/Freesound)

Os efeitos `power_off.wav` e `reset.wav` vêm do Pixabay (licença de
conteúdo do Pixabay, sem atribuição obrigatória — mantida aqui por
cortesia). O `power_on.wav` é o beep de boot do PlayStation (ver a seção
acima). `cd_seek.wav` é um recorte de
3 s (com crossfade de loop) do som de leitura do drive de CD-ROM do
PlayStation publicado em
[youtube.com/watch?v=5avty_d1rTI](https://www.youtube.com/watch?v=5avty_d1rTI),
usado como efeito sonoro do leitor durante as hesitações do emulador.

## Fontes da interface (Inter e VT323)

Todo o texto do gabinete, do painel e das telas da TV usa a fonte
[Inter](https://rsms.me/inter/) (Rasmus Andersson); o "AV 1", o volume, o
menu de imagem e o relógio da sessão usam a
[VT323](https://github.com/phoikoi/VT323) (Peter Hull). As duas são
licenciadas sob a [SIL Open Font License 1.1](https://openfontlicense.org) e
estão embutidas em `crates/platform/assets/fonts/`, com o texto da licença
ao lado. A renderização usa a crate
[fontdue](https://crates.io/crates/fontdue) (MIT/Apache-2.0/Zlib).
