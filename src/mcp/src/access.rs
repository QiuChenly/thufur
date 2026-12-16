//! When the app lets external agents in: its setting, which the helper
//! reads to open the app for an agent, report that the app is closed, or
//! refuse.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Access {
    Always,
    WhileOpen,
    #[default]
    Never,
}

impl Access {
    /// The setting's stored value, which the macOS app's defaults share.
    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::WhileOpen => "whileOpen",
            Self::Never => "never",
        }
    }

    /// The access a stored value names; anything else keeps agents out.
    pub fn parse(name: Option<&str>) -> Self {
        match name {
            Some("always") => Self::Always,
            Some("whileOpen") => Self::WhileOpen,
            _ => Self::Never,
        }
    }
}
