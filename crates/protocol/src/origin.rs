use std::fmt;

use serde::{Deserialize, Serialize};

/// A web site that may talk to the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Origin {
    /// The player application.
    #[serde(rename = "https://hauling.hexadian.com")]
    Hauling,
    /// The blueprints application.
    #[serde(rename = "https://blueprints.hexadian.com")]
    Blueprints,
    /// The player application on the developer's computer.
    #[cfg(feature = "dev-origins")]
    #[serde(rename = "http://localhost:3000")]
    DevHauling,
    /// The blueprints application on the developer's computer.
    #[cfg(feature = "dev-origins")]
    #[serde(rename = "http://localhost:3010")]
    DevBlueprints,
}

impl Origin {
    /// Every allowed origin.
    pub const ALL: &'static [Self] = &[
        Self::Hauling,
        Self::Blueprints,
        #[cfg(feature = "dev-origins")]
        Self::DevHauling,
        #[cfg(feature = "dev-origins")]
        Self::DevBlueprints,
    ];

    /// The origin whose text is exactly this one.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|o| o.as_str() == text)
    }

    /// The text browsers send in `Origin`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hauling => "https://hauling.hexadian.com",
            Self::Blueprints => "https://blueprints.hexadian.com",
            #[cfg(feature = "dev-origins")]
            Self::DevHauling => "http://localhost:3000",
            #[cfg(feature = "dev-origins")]
            Self::DevBlueprints => "http://localhost:3010",
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
