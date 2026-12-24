//! What the program says when the player opens it by hand: the Hexadian sites start it with a link.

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
        for text in [text(SPANISH), text(0x0409)] {
            assert!(text.contains("arkaivos@hexadian.com"));
            assert!(text.contains("Roberts Space"));
            assert!(text.contains("Windows"));
            assert!(!text.contains("  "), "a line of the source is badly joined");
        }
    }
}
