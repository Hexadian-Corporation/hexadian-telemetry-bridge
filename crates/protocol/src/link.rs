use crate::{Bytes, Origin, limits::LINK_BYTES};

/// Scheme registered in Windows for the bridge.
pub const LINK_SCHEME: &str = "hexadian-telemetry";

/// What a link that starts the bridge asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// Only start.
    Start,
    /// Start and expect a page of this origin that holds this secret.
    Pair {
        /// The site where the player pressed "Connect".
        origin: Origin,
        /// The secret the page created.
        secret: Bytes<32>,
    },
}

/// The link is not one of the two forms, exactly. It does not say why: the text is untrusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a valid link")]
pub struct LinkError;

impl Link {
    /// Reads the text the operating system passes to the bridge.
    pub fn parse(text: &str) -> Result<Self, LinkError> {
        if text.len() > LINK_BYTES {
            return Err(LinkError);
        }
        let rest = text
            .strip_prefix(LINK_SCHEME)
            .and_then(|rest| rest.strip_prefix("://"))
            .ok_or(LinkError)?;
        let (action, query) = rest.split_once('?').ok_or(LinkError)?;
        // Browsers may add a slash after the host.
        let action = action.strip_suffix('/').unwrap_or(action);
        let mut version = None;
        let mut origin = None;
        let mut secret = None;
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').ok_or(LinkError)?;
            let slot = match name {
                "v" => &mut version,
                "origin" => &mut origin,
                "s" => &mut secret,
                _ => return Err(LinkError),
            };
            if slot.replace(value).is_some() {
                return Err(LinkError);
            }
        }
        match (action, version, origin, secret) {
            ("start", Some("1"), None, None) => Ok(Self::Start),
            ("pair", Some("1"), Some(origin), Some(secret)) => Ok(Self::Pair {
                origin: Origin::ALL
                    .iter()
                    .copied()
                    .find(|allowed| encoded(*allowed) == origin)
                    .ok_or(LinkError)?,
                secret: Bytes::parse(secret).ok_or(LinkError)?,
            }),
            _ => Err(LinkError),
        }
    }

    /// The text a page opens.
    pub fn to_text(&self) -> String {
        match self {
            Self::Start => format!("{LINK_SCHEME}://start?v=1"),
            Self::Pair { origin, secret } => format!(
                "{LINK_SCHEME}://pair?v=1&origin={}&s={}",
                encoded(*origin),
                secret.encode()
            ),
        }
    }
}

fn encoded(origin: Origin) -> String {
    origin.as_str().replace(':', "%3A").replace('/', "%2F")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAIR: &str = "hexadian-telemetry://pair?v=1&origin=https%3A%2F%2Fhauling.hexadian.com&s=AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

    #[test]
    fn both_forms_are_read_and_written() {
        let pair = Link::Pair {
            origin: Origin::Hauling,
            secret: Bytes(std::array::from_fn(|i| i as u8)),
        };
        assert_eq!(Link::parse(PAIR), Ok(pair.clone()));
        assert_eq!(pair.to_text(), PAIR);
        assert_eq!(Link::parse(&Link::Start.to_text()), Ok(Link::Start));
        assert_eq!(
            Link::parse("hexadian-telemetry://start/?v=1"),
            Ok(Link::Start)
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let long = format!("{PAIR}{}", "A".repeat(LINK_BYTES));
        for text in [
            "",
            "hexadian-telemetry://",
            "hexadian-telemetry://start",
            "hexadian-telemetry://start?v=2",
            "hexadian-telemetry://start?v=1&v=1",
            "hexadian-telemetry://start?v=1&s=AA",
            "hexadian-telemetry://stop?v=1",
            "HEXADIAN-TELEMETRY://start?v=1",
            "https://hauling.hexadian.com/?v=1",
            "hexadian-telemetry://start?v=1 --other",
            &PAIR.replace("hauling", "evil"),
            &PAIR.replace("%3A%2F%2F", "://"),
            &PAIR[..PAIR.len() - 1],
            &format!("{PAIR}\""),
            &format!("{PAIR}&x=1"),
            &long,
        ] {
            assert_eq!(Link::parse(text), Err(LinkError), "{text}");
        }
    }

    #[test]
    fn the_secret_is_not_printed() {
        assert!(!format!("{:?}", Link::parse(PAIR)).contains("AAEC"));
    }
}
