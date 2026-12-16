//! The clipboard's configuration: which way copied content crosses between
//! the host and a guest with Thufur Tools. A machine that names none crosses
//! both ways, as a clipboard does within one computer.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Clipboard {
    Off,
    ToGuest,
    ToHost,
    #[default]
    Both,
}

impl Clipboard {
    pub fn crosses_to_guest(self) -> bool {
        matches!(self, Self::ToGuest | Self::Both)
    }

    pub fn crosses_to_host(self) -> bool {
        matches!(self, Self::ToHost | Self::Both)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `config.toml` holds the mode under `tools`, and a file without the
    /// table crosses both ways.
    #[test]
    fn a_mode_survives_the_configuration_file() {
        let mut config = crate::Config::template("Test");
        config.tools.clipboard = Clipboard::ToHost;
        let text = toml::to_string_pretty(&config).unwrap();
        let read: crate::Config = toml::from_str(&text).unwrap();
        assert_eq!(read.tools.clipboard, Clipboard::ToHost);
        let (text, _) = text.split_once("[tools]").unwrap();
        let read: crate::Config = toml::from_str(text).unwrap();
        assert_eq!(read.tools.clipboard, Clipboard::Both);
    }
}
