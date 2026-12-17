//! Newtyped identifiers.
//!
//! These are all thin wrappers over `String` rather than a single shared `Id`
//! type, so that the compiler rejects passing a [`CityId`] where a
//! [`PlanId`] is expected. Cheap to add now, invasive to add later.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(s: impl Into<String>) -> Self {
                Self(s.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_owned())
            }
        }
    };
}

id_type!(
    /// Identifies a project directory within the kingdom.
    CityId
);
id_type!(
    /// Identifies an architectural plan: the unit of work and of review.
    PlanId
);

/// Which projects the screens show. Empty means every project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFilter(pub std::collections::BTreeSet<CityId>);

impl ProjectFilter {
    /// Every project.
    pub fn all() -> Self {
        Self::default()
    }

    /// Whether every project is shown.
    pub fn is_all(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `project` is shown under this filter.
    pub fn includes(&self, project: &CityId) -> bool {
        self.0.is_empty() || self.0.contains(project)
    }

    /// The one project chosen, if exactly one is.
    pub fn single(&self) -> Option<&CityId> {
        (self.0.len() == 1).then(|| self.0.iter().next()).flatten()
    }

    /// Ticks `project` if it is not chosen, unticks it if it is.
    pub fn toggle(&mut self, project: &CityId) {
        if !self.0.remove(project) {
            self.0.insert(project.clone());
        }
    }

    /// The filter as it is written in a URL or the profile: ids joined by
    /// commas, empty for every project.
    pub fn to_query(&self) -> String {
        self.0
            .iter()
            .map(CityId::as_str)
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Reads what [`Self::to_query`] wrote; a single id is a one-project filter.
    pub fn from_query(s: &str) -> Self {
        Self(
            s.split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(CityId::new)
                .collect(),
        )
    }

    /// Drops projects that are not in `known`.
    pub fn retain_known(&mut self, known: &[CityId]) {
        self.0.retain(|p| known.contains(p));
    }
}

#[cfg(test)]
mod project_filter_tests {
    use super::*;

    #[test]
    fn empty_is_every_project() {
        let f = ProjectFilter::all();
        assert!(f.is_all());
        assert!(f.includes(&CityId::new("agora")));
        assert_eq!(f.single(), None);
    }

    #[test]
    fn several_projects_round_trip_and_include_only_themselves() {
        let f = ProjectFilter::from_query("forum, agora,");
        assert_eq!(f.to_query(), "agora,forum");
        assert!(f.includes(&CityId::new("forum")));
        assert!(!f.includes(&CityId::new("baths")));
        assert_eq!(f.single(), None);
        assert_eq!(ProjectFilter::from_query(&f.to_query()), f);
    }

    #[test]
    fn toggling_ticks_and_unticks_and_one_is_single() {
        let mut f = ProjectFilter::from_query("agora");
        assert_eq!(f.single(), Some(&CityId::new("agora")));
        f.toggle(&CityId::new("forum"));
        assert_eq!(f.to_query(), "agora,forum");
        f.toggle(&CityId::new("agora"));
        f.toggle(&CityId::new("forum"));
        assert!(f.is_all());
    }

    #[test]
    fn vanished_projects_are_dropped() {
        let mut f = ProjectFilter::from_query("agora,gone");
        f.retain_known(&[CityId::new("agora")]);
        assert_eq!(f.to_query(), "agora");
    }
}
