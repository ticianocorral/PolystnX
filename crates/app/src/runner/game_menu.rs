//! O Menu do jogo: segurar Select+Start no controle abre, na TV, tudo o que o
//! mouse faz no painel e nos botões do console.

use polystnx_platform::{tr, UiEvent};

/// O estado do console que muda as linhas do menu.
#[derive(Debug, Clone, Copy)]
pub(super) struct MenuState {
    pub(super) powered: bool,
    pub(super) lid_open: bool,
    pub(super) analog: bool,
}

/// As linhas do menu e os eventos que cada uma dispara — os mesmos dos
/// cliques. Desligado, só ficam as que valem sem o jogo.
pub(super) fn rows(st: MenuState) -> Vec<(&'static str, Vec<UiEvent>)> {
    let mut v = vec![(tr!("Resume", "Continuar"), vec![])];
    if st.powered {
        v.push((
            tr!("Save state", "Salvar estado"),
            vec![UiEvent::OpenSaveModal],
        ));
        v.push((
            tr!("Load state", "Carregar estado"),
            vec![UiEvent::OpenLoadModal],
        ));
        v.push((
            tr!("Screenshot", "Tirar print"),
            vec![UiEvent::OpenPrintModal],
        ));
        v.push((tr!("Notes", "Notas"), vec![UiEvent::TogglePause]));
    } else {
        // Com o console desligado, ligar é o que mais se quer.
        v[0] = (tr!("Power on", "Ligar"), vec![UiEvent::Quit]);
    }
    v.push((
        tr!("Memory cards", "Memory cards"),
        vec![UiEvent::OpenCards],
    ));
    if st.powered {
        v.push((
            if st.analog {
                tr!("Turn ANALOG off", "Desligar o ANALOG")
            } else {
                tr!("Turn ANALOG on", "Ligar o ANALOG")
            },
            vec![UiEvent::AnalogToggle(0)],
        ));
        v.push((
            if st.lid_open {
                tr!("Close the lid", "Fechar a tampa")
            } else {
                tr!("Open the lid", "Abrir a tampa")
            },
            vec![UiEvent::Eject],
        ));
        v.push((tr!("Reset", "Reset"), vec![UiEvent::Reset]));
        v.push((tr!("Power off", "Desligar"), vec![UiEvent::Quit]));
    }
    // Tirar o disco com o console ligado desliga antes.
    let mut eject = vec![UiEvent::Eject];
    if st.powered {
        eject.insert(0, UiEvent::Quit);
    }
    v.push((tr!("Back to the shelf", "Voltar à estante"), eject));
    v.push((
        tr!("Quit the app", "Sair do app"),
        vec![UiEvent::CloseRequested],
    ));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(powered: bool) -> Vec<Vec<UiEvent>> {
        let st = MenuState {
            powered,
            lid_open: false,
            analog: false,
        };
        rows(st).into_iter().map(|(_, e)| e).collect()
    }

    #[test]
    fn everything_is_reachable_with_the_console_on() {
        let on = events(true);
        assert!(on[0].is_empty(), "a primeira linha só fecha o menu");
        for ev in [
            UiEvent::OpenSaveModal,
            UiEvent::OpenLoadModal,
            UiEvent::OpenPrintModal,
            UiEvent::TogglePause,
            UiEvent::OpenCards,
            UiEvent::AnalogToggle(0),
            UiEvent::Eject,
            UiEvent::Reset,
            UiEvent::Quit,
            UiEvent::CloseRequested,
        ] {
            assert!(on.contains(&vec![ev]), "falta {ev:?}");
        }
        // Voltar à estante desliga primeiro.
        assert!(on.contains(&vec![UiEvent::Quit, UiEvent::Eject]));
    }

    #[test]
    fn with_the_console_off_the_first_row_powers_on() {
        assert_eq!(
            events(false),
            vec![
                vec![UiEvent::Quit],
                vec![UiEvent::OpenCards],
                vec![UiEvent::Eject],
                vec![UiEvent::CloseRequested],
            ]
        );
    }
}
