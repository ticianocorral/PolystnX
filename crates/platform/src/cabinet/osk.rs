//! O teclado na tela: um campo de texto que só o controle preenche. O
//! direcional anda pela grade, A digita, X apaga, Y troca a camada
//! (maiúsculas, símbolos), LB/RB movem o cursor, START confirma e B cancela.
//! O teclado de verdade segue valendo no mesmo passo ([`Osk::update`]).

use super::kit::{self, Box4, Pen};
use super::ui_font::Ui;
use crate::tr;
use crate::{MenuNav, Platform, TextEntryInput};

/// Colunas da grade de caracteres.
const COLS: usize = 10;
/// Linhas de caracteres (a linha de teclas especiais vem depois).
const CHAR_ROWS: usize = 4;
/// Total de linhas: caracteres + a de teclas especiais.
const ROWS: usize = CHAR_ROWS + 1;
/// Larguras (em colunas) das teclas da última linha: maiúscula, símbolos,
/// espaço, apagar, OK.
const SPECIAL_W: [usize; 5] = [2, 2, 3, 2, 1];

/// A camada de caracteres à mostra.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Lower,
    /// Maiúscula de um toque só: volta para `Lower` depois de uma letra.
    Upper,
    Symbols,
}

/// O que uma tecla da grade faz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Shift,
    Symbols,
    Space,
    Backspace,
    Ok,
}

/// As linhas de caracteres de uma camada.
fn char_rows(layer: Layer) -> [&'static str; CHAR_ROWS] {
    match layer {
        Layer::Lower => ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm._-"],
        Layer::Upper => ["1234567890", "QWERTYUIOP", "ASDFGHJKL@", "ZXCVBNM._-"],
        Layer::Symbols => ["!?#$%&*()=", ":;/\\+<>[]|", "áéíóúãõâêô", "çàüñ'\",{}~"],
    }
}

/// Quantas teclas a linha `row` tem.
fn row_len(row: usize) -> usize {
    if row < CHAR_ROWS {
        COLS
    } else {
        SPECIAL_W.len()
    }
}

/// Início e largura (em colunas) da tecla `col` da linha `row`.
fn span(row: usize, col: usize) -> (usize, usize) {
    if row < CHAR_ROWS {
        (col, 1)
    } else {
        let start: usize = SPECIAL_W[..col].iter().sum();
        (start, SPECIAL_W[col])
    }
}

/// O centro horizontal da tecla, em meias colunas — a régua que mantém o
/// cursor "no mesmo lugar" ao subir/descer entre linhas de larguras
/// diferentes.
fn center2(row: usize, col: usize) -> usize {
    let (start, w) = span(row, col);
    start * 2 + w
}

/// A tecla da linha `row` mais perto de `c2` (centro em meias colunas).
fn nearest_col(row: usize, c2: usize) -> usize {
    (0..row_len(row))
        .min_by_key(|&c| center2(row, c).abs_diff(c2))
        .unwrap_or(0)
}

/// O campo de texto editado — com cursor, limite e máscara. Todo texto
/// passa por aqui (digitado, colado, ou vindo da grade).
#[derive(Debug, Clone, Default)]
pub struct TextField {
    text: String,
    /// Posição do cursor, em caracteres (0..=len).
    cursor: usize,
    limit: usize,
    masked: bool,
}

impl TextField {
    /// `initial` já preenche o campo (cursor no fim); `limit` em caracteres
    /// vale para o que se digita: um texto antigo mais comprido entra inteiro
    /// e só pode encolher, em vez de perder o fim sem aviso;
    /// `masked` mostra `*` no lugar do texto (senhas).
    pub fn new(initial: &str, limit: usize, masked: bool) -> Self {
        let text: String = initial.chars().filter(|c| !c.is_control()).collect();
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            limit,
            masked,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// O texto como aparece na tela (`*` por caractere se mascarado).
    pub fn display(&self) -> String {
        if self.masked {
            "*".repeat(self.len())
        } else {
            self.text.clone()
        }
    }

    fn byte_at(&self, ch: usize) -> usize {
        self.text
            .char_indices()
            .nth(ch)
            .map(|(i, _)| i)
            .unwrap_or(self.text.len())
    }

    /// Insere `s` no cursor, respeitando o limite e descartando controles.
    pub fn insert_str(&mut self, s: &str) {
        for c in s.chars().filter(|c| !c.is_control()) {
            if self.len() >= self.limit {
                break;
            }
            let at = self.byte_at(self.cursor);
            self.text.insert(at, c);
            self.cursor += 1;
        }
    }

    /// Apaga o caractere antes do cursor.
    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let at = self.byte_at(self.cursor - 1);
        self.text.remove(at);
        self.cursor -= 1;
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.cursor = (self.cursor + 1).min(self.len());
    }
}

/// O que um quadro de edição decidiu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OskOutcome {
    Editing,
    /// Enter, Start ou a tecla OK: o chamador usa `field.text()`.
    Commit,
    /// Esc ou B: descarta o rascunho.
    Cancel,
    /// A janela foi fechada.
    Quit,
}

/// O efeito de apertar um botão no teclado na tela (lógica pura).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OskAct {
    None,
    Insert(char),
    Backspace,
    CursorLeft,
    CursorRight,
    Commit,
}

/// O teclado na tela: a posição na grade, a camada e se está visível.
#[derive(Debug, Clone)]
pub struct Osk {
    shown: bool,
    row: usize,
    col: usize,
    layer: Layer,
}

impl Default for Osk {
    fn default() -> Self {
        Self::new()
    }
}

impl Osk {
    pub fn new() -> Self {
        Self {
            shown: false,
            row: 1,
            col: 0,
            layer: Layer::Lower,
        }
    }

    /// Começa uma edição: `show` costuma ser `plat.last_input_was_pad()`.
    /// Sem teclado visível, qualquer botão do controle durante a edição o
    /// revela (o primeiro aperto só mostra a grade).
    pub fn begin(&mut self, show: bool) {
        *self = Self::new();
        self.shown = show;
    }

    /// Visível agora? Quem desenha o campo só chama `draw` quando sim.
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn layer(&self) -> Layer {
        self.layer
    }

    /// A posição do cursor da grade `(linha, coluna)`.
    pub fn pos(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// A tecla sob o cursor da grade.
    pub fn key(&self) -> Key {
        self.key_at(self.row, self.col)
    }

    /// A tecla da posição `(row, col)` na camada atual.
    pub fn key_at(&self, row: usize, col: usize) -> Key {
        if row < CHAR_ROWS {
            let c = char_rows(self.layer)[row].chars().nth(col).unwrap_or(' ');
            Key::Char(c)
        } else {
            match col {
                0 => Key::Shift,
                1 => Key::Symbols,
                2 => Key::Space,
                3 => Key::Backspace,
                _ => Key::Ok,
            }
        }
    }

    /// Y: minúscula → maiúscula → símbolos → minúscula.
    pub fn cycle_layer(&mut self) {
        self.layer = match self.layer {
            Layer::Lower => Layer::Upper,
            Layer::Upper => Layer::Symbols,
            Layer::Symbols => Layer::Lower,
        };
    }

    /// Move o cursor da grade (com volta nas bordas). Subir/descer mantém a
    /// posição horizontal mesmo entre linhas de larguras diferentes.
    pub fn move_cursor(&mut self, nav: MenuNav) {
        match nav {
            MenuNav::Left => {
                let n = row_len(self.row);
                self.col = (self.col + n - 1) % n;
            }
            MenuNav::Right => {
                self.col = (self.col + 1) % row_len(self.row);
            }
            MenuNav::Up | MenuNav::Down => {
                let c2 = center2(self.row, self.col);
                self.row = if nav == MenuNav::Up {
                    (self.row + ROWS - 1) % ROWS
                } else {
                    (self.row + 1) % ROWS
                };
                self.col = nearest_col(self.row, c2);
            }
            _ => {}
        }
    }

    /// Um botão do controle com o teclado visível: devolve o efeito.
    pub fn press(&mut self, nav: MenuNav) -> OskAct {
        match nav {
            MenuNav::Up | MenuNav::Down | MenuNav::Left | MenuNav::Right => {
                self.move_cursor(nav);
                OskAct::None
            }
            MenuNav::Confirm => self.activate(),
            MenuNav::X => OskAct::Backspace,
            MenuNav::Y => {
                self.cycle_layer();
                OskAct::None
            }
            MenuNav::PageUp => OskAct::CursorLeft,
            MenuNav::PageDown => OskAct::CursorRight,
            MenuNav::Start => OskAct::Commit,
            _ => OskAct::None,
        }
    }

    /// A na tecla sob o cursor.
    fn activate(&mut self) -> OskAct {
        match self.key() {
            Key::Char(c) => {
                // Maiúscula vale uma letra só.
                if self.layer == Layer::Upper {
                    self.layer = Layer::Lower;
                }
                OskAct::Insert(c)
            }
            Key::Space => OskAct::Insert(' '),
            Key::Backspace => OskAct::Backspace,
            Key::Ok => OskAct::Commit,
            Key::Shift => {
                self.layer = if self.layer == Layer::Upper {
                    Layer::Lower
                } else {
                    Layer::Upper
                };
                OskAct::None
            }
            Key::Symbols => {
                self.layer = if self.layer == Layer::Symbols {
                    Layer::Lower
                } else {
                    Layer::Symbols
                };
                OskAct::None
            }
        }
    }

    /// Um quadro de edição: o que veio do teclado de verdade (texto,
    /// Backspace, colar, copiar, Enter, Esc) e do controle (`te.pad`) cai no
    /// `field`. Digitar no teclado de verdade esconde a grade; qualquer
    /// botão do controle a mostra de volta (o primeiro aperto só revela).
    /// B sempre cancela — com a grade ou sem ela.
    pub fn update(
        &mut self,
        te: &TextEntryInput,
        field: &mut TextField,
        plat: &Platform,
    ) -> OskOutcome {
        if te.quit {
            return OskOutcome::Quit;
        }
        if !te.typed.is_empty() || te.backspace {
            self.shown = false;
        }
        if te.backspace {
            field.backspace();
        }
        field.insert_str(&te.typed);
        if let Some(paste) = &te.paste {
            field.insert_str(paste);
        }
        if te.copy {
            plat.set_clipboard_text(field.text());
        }
        let mut commit = te.commit;
        for nav in &te.pad {
            // B e Start já viraram `cancel`/`commit` na plataforma.
            if matches!(nav, MenuNav::Back | MenuNav::Start) {
                continue;
            }
            if !self.shown {
                self.shown = true;
                continue;
            }
            match self.press(*nav) {
                OskAct::Insert(c) => field.insert_str(&c.to_string()),
                OskAct::Backspace => field.backspace(),
                OskAct::CursorLeft => field.left(),
                OskAct::CursorRight => field.right(),
                OskAct::Commit => commit = true,
                OskAct::None => {}
            }
        }
        if te.cancel {
            OskOutcome::Cancel
        } else if commit {
            OskOutcome::Commit
        } else {
            OskOutcome::Editing
        }
    }

    /// Desenha o teclado e o campo, com cursor, no pé de uma área de `area`
    /// nas medidas do desenho. Escondido, não desenha nada: quem chama já
    /// mostra o próprio campo.
    pub fn draw(&self, p: &mut Pen, area: (f32, f32), field: &TextField, title: &str) {
        if !self.shown {
            return;
        }
        let l = layout(area.0, area.1);
        let (px, py, pw, ph) = l.panel;
        p.rra((px, py + 6.0, pw, ph), 14.0, (0, 0, 0), 120);
        p.border(l.panel, 14.0, 1.0, kit::BTN_EDGE, kit::hex(0x171512));
        p.caption(px + PAD, py + 12.0, title);

        // O campo rola para manter o cursor à vista.
        let (ix, iy, iw, ih) = l.input;
        p.border(l.input, 9.0, 1.0, kit::BTN_EDGE, kit::TILE);
        let st = Ui::new(15.0, kit::INK);
        let shown: Vec<char> = field.display().chars().collect();
        let cur = field.cursor().min(shown.len());
        let room = iw - 24.0;
        let mut start = 0;
        let before = |start: usize| shown[start..cur].iter().collect::<String>();
        while p.measure(st, &before(start)) > room {
            start += 1;
        }
        let caret = ix + 12.0 + p.measure(st, &before(start));
        let mut text: String = shown[start..].iter().collect();
        while p.measure(st, &text) > room + 6.0 {
            text.pop();
        }
        p.mid(ix + 12.0, iy + ih / 2.0, st, &text);
        p.rr((caret, iy + 8.0, 2.0, ih - 16.0), 0.0, kit::BLUE);

        for row in 0..ROWS {
            for col in 0..row_len(row) {
                let b = l.cell(row, col);
                let key = self.key_at(row, col);
                let sel = (row, col) == (self.row, self.col);
                let on = match key {
                    Key::Shift => self.layer == Layer::Upper,
                    Key::Symbols => self.layer == Layer::Symbols,
                    _ => false,
                };
                let ink = if sel {
                    p.rr((b.0, b.1 + 2.0, b.2, b.3), 7.0, kit::hex(0x1a3768));
                    p.grad(b, 7.0, kit::BLUE, kit::hex(0x2a559c));
                    kit::hex(0xf3f7ff)
                } else {
                    p.key(b, 7.0);
                    if on {
                        kit::BLUE_TEXT
                    } else {
                        kit::TEXT
                    }
                };
                let one;
                let label = match key {
                    Key::Char(c) => {
                        one = c.to_string();
                        one.as_str()
                    }
                    Key::Shift => "Aa",
                    Key::Symbols if on => "abc",
                    Key::Symbols => "#@!",
                    Key::Space => tr!("space", "espaço"),
                    Key::Backspace => tr!("delete", "apagar"),
                    Key::Ok => "OK",
                };
                let px = if matches!(key, Key::Char(_)) {
                    16.0
                } else {
                    13.0
                };
                let mid = b.1 + b.3 / 2.0;
                p.center(b.0 + b.2 / 2.0, mid, Ui::new(px, ink).semi(), label);
            }
        }

        let hints: [(&[&str], &str); 6] = [
            (&["A"], tr!("types", "digita")),
            (&["X"], tr!("deletes", "apaga")),
            (&["Y"], tr!("shift", "maiúsculas")),
            (&["LB RB"], "cursor"),
            (&["START"], "ok"),
            (&["B"], tr!("cancels", "cancela")),
        ];
        let x = px + (pw - p.hints_w(&hints)) / 2.0;
        p.hints(x, l.hint_mid, &hints);
    }
}

/// O respiro entre a borda do painel e o que há dentro.
const PAD: f32 = 16.0;

/// Onde cada parte do teclado fica numa área do desenho.
struct Layout {
    panel: Box4,
    input: Box4,
    hint_mid: f32,
    grid: (f32, f32),
    cell: (f32, f32),
}

impl Layout {
    fn cell(&self, row: usize, col: usize) -> Box4 {
        let (start, w) = span(row, col);
        (
            self.grid.0 + start as f32 * self.cell.0 + 3.0,
            self.grid.1 + row as f32 * self.cell.1 + 3.0,
            w as f32 * self.cell.0 - 6.0,
            self.cell.1 - 6.0,
        )
    }
}

/// Um painel de 600 por 332, centrado, a 14 do pé da área.
fn layout(w: f32, h: f32) -> Layout {
    let (pw, ph) = (600.0, 332.0);
    let (x, y) = (((w - pw) / 2.0).round(), (h - ph - 14.0).round());
    let inner = pw - 2.0 * PAD;
    Layout {
        panel: (x, y, pw, ph),
        input: (x + PAD, y + 34.0, inner, 38.0),
        hint_mid: y + ph - 24.0,
        grid: (x + PAD, y + 82.0),
        cell: (inner / COLS as f32, 40.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_inserts_at_the_cursor_and_respects_the_limit() {
        // mais comprido que o limite: inteiro, mas não cresce
        let mut old = TextField::new("abcdef", 4, false);
        old.insert_str("x");
        assert_eq!(old.text(), "abcdef");
        old.backspace();
        assert_eq!(old.text(), "abcde");

        let mut f = TextField::new("ab", 4, false);
        f.left();
        f.insert_str("X");
        assert_eq!(f.text(), "aXb");
        assert_eq!(f.cursor(), 2);
        f.insert_str("123456");
        assert_eq!(f.text(), "aX1b");
        assert_eq!(f.len(), 4);
    }

    #[test]
    fn field_backspace_and_cursor_edges() {
        let mut f = TextField::new("áé", 10, false);
        f.backspace();
        assert_eq!(f.text(), "á");
        f.left();
        f.left();
        assert_eq!(f.cursor(), 0);
        f.backspace();
        assert_eq!(f.text(), "á");
        f.right();
        f.right();
        assert_eq!(f.cursor(), 1);
    }

    #[test]
    fn field_drops_control_characters_and_masks() {
        let mut f = TextField::new("", 10, true);
        f.insert_str("ab\ncd\t");
        assert_eq!(f.text(), "abcd");
        assert_eq!(f.display(), "****");
        assert!(f.is_masked());
    }

    #[test]
    fn grid_wraps_horizontally_and_vertically() {
        let mut o = Osk::new();
        o.begin(true);
        // começa na linha das letras (q).
        assert_eq!(o.key(), Key::Char('q'));
        o.move_cursor(MenuNav::Left);
        assert_eq!(o.key(), Key::Char('p'));
        o.move_cursor(MenuNav::Right);
        assert_eq!(o.key(), Key::Char('q'));
        o.move_cursor(MenuNav::Up);
        assert_eq!(o.key(), Key::Char('1'));
        o.move_cursor(MenuNav::Up); // dá a volta para a linha especial
        assert_eq!(o.pos().0, CHAR_ROWS);
    }

    #[test]
    fn vertical_moves_keep_the_horizontal_position_across_row_widths() {
        let mut o = Osk::new();
        o.begin(true);
        // 'p' (coluna 9, borda direita) desce para zxc.. e depois para OK.
        o.move_cursor(MenuNav::Left); // p
        o.move_cursor(MenuNav::Down); // l/@
        o.move_cursor(MenuNav::Down); // '-'
        assert_eq!(o.key(), Key::Char('-'));
        o.move_cursor(MenuNav::Down);
        assert_eq!(o.key(), Key::Ok);
        o.move_cursor(MenuNav::Up);
        assert_eq!(o.key(), Key::Char('-'));
        // 'q' (esquerda) desce até Aa e volta para a mesma coluna.
        let mut o = Osk::new();
        o.begin(true);
        for _ in 0..2 {
            o.move_cursor(MenuNav::Down);
        }
        assert_eq!(o.key(), Key::Char('z'));
        o.move_cursor(MenuNav::Down);
        assert_eq!(o.key(), Key::Shift);
        o.move_cursor(MenuNav::Up);
        assert_eq!(o.key(), Key::Char('z'));
    }

    #[test]
    fn every_required_symbol_is_reachable() {
        for want in "@._-:/+".chars() {
            let found = [Layer::Lower, Layer::Symbols]
                .iter()
                .any(|l| char_rows(*l).iter().any(|r| r.contains(want)));
            assert!(found, "falta {want:?} na grade");
        }
        // Linhas todas com 10 colunas.
        for l in [Layer::Lower, Layer::Upper, Layer::Symbols] {
            for r in char_rows(l) {
                assert_eq!(r.chars().count(), COLS, "{r}");
            }
        }
    }

    #[test]
    fn a_types_and_one_shot_shift_returns_to_lowercase() {
        let mut o = Osk::new();
        o.begin(true);
        assert_eq!(o.press(MenuNav::Y), OskAct::None);
        assert_eq!(o.layer(), Layer::Upper);
        assert_eq!(o.press(MenuNav::Confirm), OskAct::Insert('Q'));
        assert_eq!(o.layer(), Layer::Lower);
        assert_eq!(o.press(MenuNav::Confirm), OskAct::Insert('q'));
    }

    #[test]
    fn y_cycles_layers_and_x_backspaces() {
        let mut o = Osk::new();
        o.begin(true);
        o.press(MenuNav::Y);
        o.press(MenuNav::Y);
        assert_eq!(o.layer(), Layer::Symbols);
        o.press(MenuNav::Y);
        assert_eq!(o.layer(), Layer::Lower);
        assert_eq!(o.press(MenuNav::X), OskAct::Backspace);
        assert_eq!(o.press(MenuNav::PageUp), OskAct::CursorLeft);
        assert_eq!(o.press(MenuNav::PageDown), OskAct::CursorRight);
        assert_eq!(o.press(MenuNav::Start), OskAct::Commit);
    }

    #[test]
    fn special_row_keys_act() {
        let mut o = Osk::new();
        o.begin(true);
        for _ in 0..3 {
            o.move_cursor(MenuNav::Down);
        }
        assert_eq!(o.key(), Key::Shift);
        o.move_cursor(MenuNav::Right); // símbolos
        assert_eq!(o.press(MenuNav::Confirm), OskAct::None);
        assert_eq!(o.layer(), Layer::Symbols);
        assert_eq!(o.press(MenuNav::Confirm), OskAct::None);
        assert_eq!(o.layer(), Layer::Lower);
        o.move_cursor(MenuNav::Right); // espaço
        assert_eq!(o.press(MenuNav::Confirm), OskAct::Insert(' '));
        o.move_cursor(MenuNav::Right); // apagar
        assert_eq!(o.press(MenuNav::Confirm), OskAct::Backspace);
        o.move_cursor(MenuNav::Right); // OK
        assert_eq!(o.press(MenuNav::Confirm), OskAct::Commit);
    }

    #[test]
    fn the_keyboard_fits_the_glass_and_the_dialogs() {
        for (w, h) in [(kit::GLASS_W, 610.0), (kit::FLAT_W, kit::FLAT_H)] {
            let l = layout(w, h);
            let (x, y, pw, ph) = l.panel;
            assert!(x >= 0.0 && y >= 0.0 && x + pw <= w && y + ph <= h);
            let ok = l.cell(ROWS - 1, SPECIAL_W.len() - 1);
            assert!(ok.0 + ok.2 <= x + pw - PAD);
            assert!(ok.1 + ok.3 < l.hint_mid - 10.0);
            assert!(l.input.1 + l.input.3 < l.cell(0, 0).1);
        }
    }
}
