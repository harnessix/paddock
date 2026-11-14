//! paddock's network model (NET2): one subject for every rule set, one
//! rule format, and one decision for every backend that sends traffic
//! through a paddock proxy.
//!
//! Step 1 of NET2 builds the model without new behavior:
//!
//! - [`rule`]: the rule of the macOS guest firewall, moved here with the
//!   same serde. `macvm::firewall` re-exports it.
//! - [`decide()`]: the walk of section 2.4. `macvm::firewall::decide` and
//!   the list check of the host proxy (`proxy::allow::Allowlist::check`)
//!   call it. `Allowlist` is a view of the rules with `app = "*"`.
//! - [`subject`]: `app:NAME`, `agent:H`, `project:P`, `run:ID`, `all`.
//! - [`sources`]: `--allow`, `[network] allow` and `[network] endpoints`
//!   as read-only rules.
//! - [`app`]: `paddock net status|explain|check` for `app:` subjects, on
//!   top of the guest code.
//!
//! The JSON of `paddock net status|explain|check` has `v = 2`
//! ([`V`]). `paddock net rules|log|mode` are aliases of `paddock app
//! rules|connections|network` and print their JSON of `v = 1`.

pub mod app;
pub mod decide;
pub mod rule;
pub mod sources;
pub mod subject;
pub mod text;

pub use decide::{
    decide, in_list, list_check, Ctx, Decision, ListMiss, Mode, Outcome, Step, Trace,
};
pub use rule::{Conn, Rule};
pub use subject::{Kind, Subject, SubjectJson};

/// The version of the JSON of `paddock net status`, `explain` and `check`.
pub const V: u32 = 2;

#[cfg(test)]
mod equivalence_tests;
#[cfg(test)]
mod tests;
