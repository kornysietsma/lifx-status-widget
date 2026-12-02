//! Status names and lookup.

use crate::config::{Config, StatusDef};

/// A status the bulb can be set to: one of the configured ones, or the
/// built-in Off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusRef {
    /// Index into [`Config::statuses`].
    Configured(usize),
    Off,
}

/// Normalise a status name for comparison: trimmed, lowercase, with runs of
/// spaces, hyphens and underscores collapsed to a single `-`.
/// So `Do Not Disturb`, `do-not-disturb` and `DO_NOT_DISTURB` are all equal.
pub fn normalise(name: &str) -> String {
    name.split([' ', '-', '_'])
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

impl Config {
    /// Find a status by name or alias, using [`normalise`]. `off` is always
    /// recognised.
    pub fn find_status(&self, name: &str) -> Option<StatusRef> {
        let key = normalise(name);
        if key == "off" {
            return Some(StatusRef::Off);
        }
        self.statuses
            .iter()
            .position(|s| {
                std::iter::once(&s.name)
                    .chain(&s.aliases)
                    .any(|n| normalise(n) == key)
            })
            .map(StatusRef::Configured)
    }

    /// The configured status for a [`StatusRef`]; `None` for Off.
    pub fn status_def(&self, status: StatusRef) -> Option<&StatusDef> {
        match status {
            StatusRef::Configured(i) => self.statuses.get(i),
            StatusRef::Off => None,
        }
    }

    /// Display name for a [`StatusRef`].
    pub fn status_name(&self, status: StatusRef) -> &str {
        self.status_def(status).map_or("Off", |s| s.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_treats_case_spaces_hyphens_underscores_alike() {
        for n in [
            "Do Not Disturb",
            "do-not-disturb",
            "DO_NOT_DISTURB",
            "  do  not--disturb ",
        ] {
            assert_eq!(normalise(n), "do-not-disturb", "{n:?}");
        }
    }

    #[test]
    fn find_status_by_any_spelling() {
        let c = Config::default();
        let dnd = c.find_status("Do Not Disturb").unwrap();
        assert_eq!(c.find_status("do-not-disturb"), Some(dnd));
        assert_eq!(c.find_status("DO_NOT_DISTURB"), Some(dnd));
        assert_eq!(c.status_name(dnd), "Do Not Disturb");
        assert_eq!(c.find_status("meeting"), Some(StatusRef::Configured(1)));
    }

    #[test]
    fn off_is_built_in() {
        let c = Config::default();
        assert_eq!(c.find_status("OFF"), Some(StatusRef::Off));
        assert_eq!(c.status_name(StatusRef::Off), "Off");
        assert_eq!(c.status_def(StatusRef::Off), None);
    }

    #[test]
    fn find_status_by_alias() {
        let mut c = Config::default();
        c.statuses[4].aliases = vec!["dnd".into()];
        assert_eq!(c.find_status("DND"), Some(StatusRef::Configured(4)));
    }

    #[test]
    fn unknown_name_is_none() {
        assert_eq!(Config::default().find_status("lunch"), None);
    }
}
