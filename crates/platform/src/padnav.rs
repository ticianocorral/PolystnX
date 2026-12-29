//! O controle DENTRO do jogo: o jogo é dono de todos os botões, então o menu
//! só abre com um acorde — Select+Start segurados. Aqui fica só o relógio
//! dele; os botões vêm do `Platform`.

use std::time::{Duration, Instant};

/// Quanto tempo Select+Start precisam ficar apertados para abrir o menu.
pub(crate) const CHORD_HOLD: Duration = Duration::from_millis(800);

/// O relógio do acorde Select+Start.
#[derive(Debug, Default)]
pub(crate) struct Chord {
    since: Option<Instant>,
    /// Já disparou nesta pressão: só rearma depois de soltar os dois, e até
    /// lá Select e Start continuam escondidos do jogo.
    latched: bool,
}

/// O que o acorde decidiu numa leitura.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ChordOut {
    /// Abrir o menu agora (uma vez por pressão).
    pub fire: bool,
    /// Esconder Select e Start do jogo nesta leitura.
    pub swallow: bool,
}

impl Chord {
    /// `both`: os dois apertados no mesmo controle; `any`: ao menos um deles.
    pub(crate) fn update(&mut self, both: bool, any: bool, now: Instant) -> ChordOut {
        if self.latched {
            self.latched = any;
            return ChordOut {
                fire: false,
                swallow: any,
            };
        }
        if !both {
            // Um botão só não é acorde: o jogo o recebe normalmente.
            self.since = None;
            return ChordOut::default();
        }
        let fire = now.duration_since(*self.since.get_or_insert(now)) >= CHORD_HOLD;
        if fire {
            self.since = None;
            self.latched = true;
        }
        ChordOut {
            fire,
            swallow: true,
        }
    }
}

/// Analógico inclinado além daqui (de 0 a 32767, por eixo) conta como a seta
/// do direcional: uns 40% do curso, com folga para controles gastos.
const STICK_PRESS: i16 = 13_000;

/// O analógico no eixo dado aponta para o lado de `sign` (-1 ou 1).
pub(crate) fn stick_points(value: i16, sign: i32) -> bool {
    i32::from(value) * sign > i32::from(STICK_PRESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn chord_fires_once_per_hold() {
        let (mut c, t) = (Chord::default(), Instant::now());
        let fired = (0..200)
            .filter(|i| c.update(true, true, t + MS(i * 16)).fire)
            .count();
        assert_eq!(fired, 1);
        // Soltar só um não rearma; soltar os dois, sim.
        assert!(c.update(false, true, t + MS(4000)).swallow);
        assert_eq!(c.update(false, false, t + MS(4016)), ChordOut::default());
        assert!(!c.update(true, true, t + MS(4032)).fire);
        assert!(c.update(true, true, t + MS(4900)).fire);
    }

    #[test]
    fn a_short_press_never_fires_and_starts_over() {
        let (mut c, t) = (Chord::default(), Instant::now());
        assert!(!c.update(true, true, t).fire);
        assert!(!c.update(true, true, t + MS(700)).fire);
        assert_eq!(c.update(false, false, t + MS(710)), ChordOut::default());
        assert!(!c.update(true, true, t + MS(720)).fire);
        assert!(!c.update(true, true, t + MS(1500)).fire);
    }

    #[test]
    fn one_button_alone_reaches_the_game() {
        let (mut c, t) = (Chord::default(), Instant::now());
        for i in 0..100 {
            assert_eq!(c.update(false, true, t + MS(i * 16)), ChordOut::default());
        }
    }

    #[test]
    fn the_stick_needs_a_real_push() {
        assert!(!stick_points(4000, 1) && !stick_points(-4000, -1));
        assert!(stick_points(20_000, 1) && !stick_points(20_000, -1));
        assert!(stick_points(i16::MIN, -1) && !stick_points(i16::MIN, 1));
    }
}
