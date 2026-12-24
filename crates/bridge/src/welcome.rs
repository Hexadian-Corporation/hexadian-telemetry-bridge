//! What the program says in a window: what it is, when the player opens it by hand, and why it could not
//! start, when a Hexadian site opened it.

use hexadian_telemetry_protocol::Origin;

/// The name in the title of the window.
pub const TITLE: &str = "Hexadian Telemetry Bridge";
/// The site that the window offers to open.
pub const SITE: Origin = Origin::Hauling;

/// Low bits of a language of Windows.
const SPANISH: u16 = 0x0a;

/// What it does, its limits, how it uses data, who is behind it, and the question.
#[must_use]
pub const fn text(language: u16) -> &'static str {
    if language & 0x3ff == SPANISH {
        "Este programa permite que las páginas de Hexadian que abras en este ordenador lean la telemetría \
         que Star Citizen ofrece en este mismo ordenador.\n\n\
         No tienes que abrirlo tú: se inicia cuando pulsas «Conectar» en la página y se cierra solo.\n\n\
         • Solo lee. No envía nada al juego ni toca sus archivos.\n\
         • No sube nada a internet. Guarda en este ordenador los registros que escriben las páginas, y \
         puedes borrarlos desde ellas. Al desinstalarlo se borran.\n\
         • Si pediste recordar la contraseña de la telemetría, pulsa «Olvidar» en la página antes de \
         desinstalarlo: Windows no la borra.\n\
         • Solo funciona en Windows, con la telemetría activada en las opciones del juego y con las \
         versiones del juego compatibles.\n\n\
         Ayuda y privacidad: arkaivos@hexadian.com\n\n\
         Es un proyecto no oficial e independiente. Roberts Space Industries y Cloud Imperium Games no lo \
         avalan ni le dan soporte.\n\n\
         ¿Abrir ahora la página de Hexadian?"
    } else {
        "This program lets the Hexadian pages that you open on this computer read the telemetry that Star \
         Citizen offers on this same computer.\n\n\
         You do not need to open it: it starts when you press \"Connect\" on the page, and closes by \
         itself.\n\n\
         • It only reads. It sends nothing to the game and does not touch its files.\n\
         • It uploads nothing. It keeps on this computer the records that the pages write, and you can \
         delete them from the pages. Uninstalling it deletes them.\n\
         • If you asked it to remember the telemetry passphrase, press \"Forget\" on the page before you \
         uninstall it: Windows does not delete it.\n\
         • It works only on Windows, with the telemetry turned on in the options of the game, and with the \
         supported versions of the game.\n\n\
         Help and privacy: arkaivos@hexadian.com\n\n\
         This project is unofficial and independent. It is neither endorsed nor supported by Roberts Space \
         Industries or Cloud Imperium Games.\n\n\
         Open the Hexadian page now?"
    }
}

/// Why it did not start and what to do. Only a page of Hexadian that the player has just used leads here.
#[must_use]
pub const fn failure(language: u16, port_taken: bool) -> &'static str {
    match (language & 0x3ff == SPANISH, port_taken) {
        (true, true) => {
            "No se ha podido iniciar: otro programa, u otro usuario de Windows en este ordenador, está \
             usando su puerto.\n\n\
             Cierra ese programa o la sesión del otro usuario y vuelve a pulsar «Conectar» en la página.\n\n\
             Ayuda: arkaivos@hexadian.com"
        }
        (true, false) => {
            "No se ha podido iniciar: Windows no le ha dejado abrir sus datos u otra cosa que necesita.\n\n\
             Reinicia el ordenador y vuelve a pulsar «Conectar» en la página. Si se repite, desinstalarlo \
             y volver a instalarlo borra sus datos y lo deja como nuevo.\n\n\
             Ayuda: arkaivos@hexadian.com"
        }
        (false, true) => {
            "It could not start: another program, or another Windows user of this computer, is using its \
             port.\n\n\
             Close that program, or sign that user out, and press \"Connect\" on the page again.\n\n\
             Help: arkaivos@hexadian.com"
        }
        (false, false) => {
            "It could not start: Windows did not let it open its data or something else that it needs.\n\n\
             Restart the computer and press \"Connect\" on the page again. If it happens again, \
             uninstalling it and installing it again deletes its data and starts afresh.\n\n\
             Help: arkaivos@hexadian.com"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_speaks_the_language_of_windows() {
        for spanish in [0x040a, 0x0c0a, 0x080a] {
            assert!(text(spanish).starts_with("Este programa"));
        }
        for other in [0x0409, 0x040c, 0] {
            assert!(text(other).starts_with("This program"));
        }
    }

    #[test]
    fn both_say_who_is_behind_and_whom_to_ask() {
        let spanish = [
            "Solo lee",
            "No sube nada",
            "«Olvidar»",
            "Solo funciona en Windows",
            "no oficial",
        ];
        let english = [
            "only reads",
            "uploads nothing",
            "\"Forget\"",
            "only on Windows",
            "unofficial",
        ];
        for (text, required) in [(text(SPANISH), spanish), (text(0x0409), english)] {
            for words in required {
                assert!(text.contains(words), "{words}");
            }
            for words in ["arkaivos@hexadian.com", "Roberts Space", "Cloud Imperium"] {
                assert!(text.contains(words), "{words}");
            }
            assert!(!text.contains("  "), "a line of the source is badly joined");
        }
    }

    #[test]
    fn a_failure_says_what_to_do() {
        for (language, port, button) in [
            (SPANISH, "puerto", "«Conectar»"),
            (0x0409, "port.", "\"Connect\""),
        ] {
            for port_taken in [true, false] {
                let text = failure(language, port_taken);
                assert_eq!(text.contains(port), port_taken);
                assert!(text.contains(button) && text.contains("arkaivos@hexadian.com"));
                assert!(!text.contains("  "), "a line of the source is badly joined");
            }
        }
    }
}
