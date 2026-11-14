//! The subject of a rule set (NET2 section 2.1): an app profile, an agent
//! (harness), a project folder, one running sandbox, or all of them. The
//! host knows the subject of every connection for sure, because each
//! subject has its own proxy socket or port.
//!
//! Written `app:NAME`, `app:NAME--N`, `agent:HARNESS`, `project:PATH`,
//! `run:ID` or `all`. Step 1 of NET2 has the rules of `app:` subjects
//! only; the other kinds parse, and the commands say that they come later.

use anyhow::{bail, Result};
use serde::Serialize;

/// The separator of an app instance: `notes--2`.
const INSTANCE_SEP: &str = "--";
/// The highest instance number, as `macvm::instance::MAX`.
const MAX_INSTANCE: u32 = 99;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    App,
    Agent,
    Project,
    Run,
    All,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Agent => "agent",
            Self::Project => "project",
            Self::Run => "run",
            Self::All => "all",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "app" => Self::App,
            "agent" => Self::Agent,
            "project" => Self::Project,
            "run" => Self::Run,
            "all" => Self::All,
            _ => return None,
        })
    }
}

/// One subject. `name` is empty for `all`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Subject {
    pub kind: Kind,
    pub name: String,
    /// The instance of an app profile, 2 or more. Instance 1 has none.
    pub instance: Option<u32>,
}

/// The JSON form of a subject (NET2 section 6.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubjectJson {
    pub kind: Kind,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<u32>,
    pub id: String,
}

impl Subject {
    /// The subject of an app profile key: `notes`, or `notes--2` for an
    /// instance. A key whose suffix is no instance number stays whole.
    pub fn app(key: &str) -> Self {
        // `notes--02` is no instance key: the digits must be the number.
        let (name, instance) = match key.rsplit_once(INSTANCE_SEP) {
            Some((name, d)) if !name.is_empty() => match d.parse::<u32>() {
                Ok(n) if (2..=MAX_INSTANCE).contains(&n) && d == n.to_string() => (name, Some(n)),
                _ => (key, None),
            },
            _ => (key, None),
        };
        Self {
            kind: Kind::App,
            name: name.to_string(),
            instance,
        }
    }

    pub fn all() -> Self {
        Self {
            kind: Kind::All,
            name: String::new(),
            instance: None,
        }
    }

    /// Parse `KIND:NAME` or `all`. A bare name is an error here: the CLI
    /// resolves it first ([`crate::net::resolve`]).
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text == "all" {
            return Ok(Self::all());
        }
        let Some((kind, name)) = text.split_once(':') else {
            bail!(super::text::subject_bare(text));
        };
        let Some(kind) = Kind::parse(kind) else {
            bail!(super::text::subject_bad_kind(kind));
        };
        if kind == Kind::All {
            bail!(super::text::subject_all_has_no_name(text));
        }
        if name.is_empty() {
            bail!(super::text::subject_no_name(kind.word()));
        }
        Ok(match kind {
            Kind::App => Self::app(name),
            _ => Self {
                kind,
                name: name.to_string(),
                instance: None,
            },
        })
    }

    /// The key of an app profile: `notes` or `notes--2`. For the other
    /// kinds, the name.
    pub fn key(&self) -> String {
        match self.instance {
            Some(n) => format!("{}{INSTANCE_SEP}{n}", self.name), // not user text
            None => self.name.clone(),
        }
    }

    /// The string that the CLI takes: `app:notes--2`, `agent:claude`, `all`.
    pub fn id(&self) -> String {
        match self.kind {
            Kind::All => "all".into(),
            k => format!("{}:{}", k.word(), self.key()), // not user text
        }
    }

    pub fn json(&self) -> SubjectJson {
        SubjectJson {
            kind: self.kind,
            name: self.name.clone(),
            instance: self.instance,
            id: self.id(),
        }
    }
}

impl std::fmt::Display for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.id())
    }
}
