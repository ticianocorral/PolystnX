//! O cursor da estante no controle, igual ao do SixteeN: o direcional anda
//! pelas capas, sobe para os botões do alto e vai à direita para o painel.
//! Só a lógica, sem desenho.

use polystnx_platform::MenuNav;

use crate::shelf_view::{tools, Tool, Zone, STRIP_VIS};

/// Onde o foco do controle está.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Covers,
    Header(Tool),
    /// Um botão do painel, na ordem em que foram desenhados.
    Panel(usize),
}

/// O que um botão pede ao laço da estante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    None,
    Play,
    Back,
    Settings,
    ToggleFavorite,
    Open(Tool),
    PanelButton(usize),
    /// A aba vizinha do painel; `true` = a próxima.
    Tab(bool),
}

/// Quantos jogos há em cada parte, a forma da grade e os botões do painel.
#[derive(Debug, Clone, Copy)]
pub struct Sizes {
    pub fav: usize,
    pub all: usize,
    pub cols: usize,
    pub rows: usize,
    pub panel: usize,
    /// A sugestão da noite está entre os botões do alto.
    pub night: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub zone: Zone,
    pub idx: usize,
    /// A primeira fileira da grade e o primeiro favorito à vista.
    pub top: usize,
    pub fav_first: usize,
    pub focus: Focus,
}

impl Default for Cursor {
    fn default() -> Self {
        Self {
            zone: Zone::All,
            idx: 0,
            top: 0,
            fav_first: 0,
            focus: Focus::Covers,
        }
    }
}

impl Cursor {
    /// Traz tudo para dentro do que existe agora, com a escolhida à vista.
    pub fn settle(&mut self, s: &Sizes) {
        if self.zone == Zone::Fav && s.fav == 0 {
            (self.zone, self.idx) = (Zone::All, 0);
        }
        let len = if self.zone == Zone::Fav { s.fav } else { s.all };
        self.idx = self.idx.min(len.saturating_sub(1));
        self.fav_first = self.fav_first.min(s.fav.saturating_sub(STRIP_VIS));
        self.top = self.top.min(s.all.div_ceil(s.cols).saturating_sub(s.rows));
        let follow =
            |first: usize, at: usize, vis: usize| first.clamp((at + 1).saturating_sub(vis), at);
        match self.zone {
            Zone::Fav => self.fav_first = follow(self.fav_first, self.idx, STRIP_VIS),
            Zone::All => self.top = follow(self.top, self.idx / s.cols, s.rows),
        }
    }

    /// As setas da faixa de favoritos: a janela anda e o cursor dela vai
    /// junto.
    pub fn slide(&mut self, right: bool, s: &Sizes) {
        self.fav_first = if right {
            (self.fav_first + 1).min(s.fav.saturating_sub(STRIP_VIS))
        } else {
            self.fav_first.saturating_sub(1)
        };
        if self.zone == Zone::Fav {
            let last = self.fav_first + STRIP_VIS - 1;
            self.idx = self.idx.clamp(self.fav_first, last);
        }
    }

    /// Um botão do controle: anda o foco ou devolve o que fazer.
    pub fn step(&mut self, nav: MenuNav, s: &Sizes) -> Act {
        // Estes valem em qualquer lugar da estante.
        match nav {
            MenuNav::Y => return Act::Open(Tool::Album),
            MenuNav::Select => return Act::Open(Tool::History),
            MenuNav::Start => return Act::Settings,
            MenuNav::X => return Act::ToggleFavorite,
            MenuNav::TabPrev => return Act::Tab(false),
            MenuNav::TabNext => return Act::Tab(true),
            _ => {}
        }
        let tools = tools(s.night);
        match self.focus {
            Focus::Covers => self.step_covers(nav, s),
            Focus::Header(tool) => {
                let at = tools.iter().position(|t| *t == tool).unwrap_or(0);
                match nav {
                    MenuNav::Left => self.focus = Focus::Header(tools[at.saturating_sub(1)]),
                    MenuNav::Right => {
                        self.focus = Focus::Header(tools[(at + 1).min(tools.len() - 1)])
                    }
                    MenuNav::Down | MenuNav::Back => self.focus = Focus::Covers,
                    MenuNav::Confirm => return Act::Open(tool),
                    _ => {}
                }
                Act::None
            }
            Focus::Panel(i) => {
                match nav {
                    MenuNav::Up => self.focus = Focus::Panel(i.saturating_sub(1)),
                    MenuNav::Down => {
                        self.focus = Focus::Panel((i + 1).min(s.panel.saturating_sub(1)))
                    }
                    MenuNav::Left | MenuNav::Back => self.focus = Focus::Covers,
                    MenuNav::Confirm => return Act::PanelButton(i),
                    _ => {}
                }
                Act::None
            }
        }
    }

    fn step_covers(&mut self, nav: MenuNav, s: &Sizes) -> Act {
        let fav = self.zone == Zone::Fav;
        let len = if fav { s.fav } else { s.all };
        let last = len.saturating_sub(1);
        let page = s.cols * s.rows;
        match nav {
            MenuNav::Back => return Act::Back,
            MenuNav::Confirm => return Act::Play,
            MenuNav::Left => self.idx = self.idx.saturating_sub(1),
            MenuNav::Right => {
                let edge = self.idx >= last || (!fav && self.idx % s.cols == s.cols - 1);
                if edge && s.panel > 0 {
                    self.focus = Focus::Panel(0);
                } else {
                    self.idx = (self.idx + 1).min(last);
                }
            }
            MenuNav::Up if fav || (s.fav == 0 && self.idx < s.cols) => {
                // Sobe para o botão do alto na coluna proporcional.
                let span = if fav { STRIP_VIS } else { s.cols };
                let col = if fav {
                    self.idx - self.fav_first
                } else {
                    self.idx
                };
                let tools = tools(s.night);
                let i = col * tools.len() / span;
                self.focus = Focus::Header(tools[i.min(tools.len() - 1)]);
            }
            MenuNav::Up if self.idx < s.cols => {
                self.zone = Zone::Fav;
                self.idx = (self.fav_first + self.idx).min(s.fav - 1);
            }
            MenuNav::Up => self.idx -= s.cols,
            MenuNav::Down if fav => {
                let col = self.idx - self.fav_first;
                self.zone = Zone::All;
                self.idx = (self.top * s.cols + col.min(s.cols - 1)).min(s.all.saturating_sub(1));
            }
            MenuNav::Down => {
                if self.idx / s.cols < last / s.cols {
                    self.idx = (self.idx + s.cols).min(last);
                }
            }
            MenuNav::PageUp if !fav => self.idx = self.idx.saturating_sub(page),
            MenuNav::PageDown if !fav => self.idx = (self.idx + page).min(last),
            MenuNav::Home => {
                self.zone = if s.fav > 0 { Zone::Fav } else { Zone::All };
                self.idx = 0;
            }
            MenuNav::End => {
                self.zone = Zone::All;
                self.idx = s.all.saturating_sub(1);
            }
            _ => {}
        }
        Act::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Sizes = Sizes {
        fav: 6,
        all: 20,
        cols: 3,
        rows: 3,
        panel: 5,
        night: false,
    };

    fn go(c: &mut Cursor, s: &Sizes, navs: &[MenuNav]) {
        for n in navs {
            assert_eq!(c.step(*n, s), Act::None);
            c.settle(s);
        }
    }

    #[test]
    fn up_goes_from_the_grid_to_favorites_and_then_to_the_buttons() {
        let mut c = Cursor {
            idx: 4,
            ..Cursor::default()
        };
        go(&mut c, &S, &[MenuNav::Up]);
        assert_eq!((c.zone, c.idx), (Zone::All, 1));
        go(&mut c, &S, &[MenuNav::Up]);
        assert_eq!((c.zone, c.idx), (Zone::Fav, 1));
        go(&mut c, &S, &[MenuNav::Up]);
        assert_eq!(c.focus, Focus::Header(Tool::Refresh));
        assert_eq!(c.step(MenuNav::Confirm, &S), Act::Open(Tool::Refresh));
        go(&mut c, &S, &[MenuNav::Down, MenuNav::Down]);
        assert_eq!((c.focus, c.zone, c.idx), (Focus::Covers, Zone::All, 1));
    }

    #[test]
    fn the_nightly_pick_is_only_reachable_when_it_is_on() {
        let left = [MenuNav::Up, MenuNav::Up, MenuNav::Left, MenuNav::Left];
        for (night, first) in [(false, Tool::Album), (true, Tool::Night)] {
            let mut c = Cursor::default();
            go(&mut c, &Sizes { night, ..S }, &left);
            assert_eq!(c.focus, Focus::Header(first));
        }
    }

    #[test]
    fn right_at_the_edge_enters_the_panel_and_back_leaves_it() {
        let mut c = Cursor::default();
        go(
            &mut c,
            &S,
            &[MenuNav::Right, MenuNav::Right, MenuNav::Right],
        );
        assert_eq!((c.idx, c.focus), (2, Focus::Panel(0)));
        go(&mut c, &S, &[MenuNav::Down]);
        assert_eq!(c.step(MenuNav::Confirm, &S), Act::PanelButton(1));
        go(&mut c, &S, &[MenuNav::Back]);
        assert_eq!(c.focus, Focus::Covers);
        assert_eq!(c.step(MenuNav::Back, &S), Act::Back);
    }

    #[test]
    fn the_window_follows_the_cursor() {
        let mut c = Cursor::default();
        go(&mut c, &S, &[MenuNav::End]);
        assert_eq!((c.idx, c.top), (19, 4));
        // A última fileira é curta: descer para ela para no último jogo.
        go(&mut c, &S, &[MenuNav::Up, MenuNav::Down, MenuNav::Down]);
        assert_eq!(c.idx, 19);
        go(&mut c, &S, &[MenuNav::Home]);
        c.slide(true, &S);
        assert_eq!((c.fav_first, c.idx), (1, 1));
        // Menos jogos (uma busca): tudo volta para dentro.
        let few = Sizes {
            fav: 0,
            all: 2,
            ..S
        };
        c.settle(&few);
        assert_eq!((c.zone, c.idx, c.top, c.fav_first), (Zone::All, 0, 0, 0));
    }

    #[test]
    fn nothing_breaks_on_an_empty_search() {
        let none = Sizes {
            fav: 0,
            all: 0,
            panel: 0,
            ..S
        };
        for nav in [
            MenuNav::Up,
            MenuNav::Down,
            MenuNav::Left,
            MenuNav::Right,
            MenuNav::PageDown,
            MenuNav::End,
        ] {
            let mut c = Cursor::default();
            c.step(nav, &none);
            c.settle(&none);
            assert_eq!(c.idx, 0);
        }
    }
}
