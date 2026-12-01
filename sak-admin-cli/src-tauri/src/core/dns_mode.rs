//! the dns mode of a deployment: which addresses below its root domain it has

use serde::{Deserialize, Serialize};
use std::fmt;

/// `domain` manages `<root domain>` and `*.<root domain>`, `subdomain` (the default)
/// `<name>.<root domain>` and `*.<name>.<root domain>`
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum DnsMode {
    Domain,
    #[default]
    Subdomain,
}

impl DnsMode {
    /// from the record name (`DeploymentSpec::record_names`); none for another name
    pub fn of_record(record: &str, name: &str) -> Option<DnsMode> {
        match record {
            "@" | "*" => Some(DnsMode::Domain),
            _ if record == name || record.strip_prefix("*.") == Some(name) => {
                Some(DnsMode::Subdomain)
            }
            _ => None,
        }
    }

    pub const ALL: [DnsMode; 2] = [DnsMode::Domain, DnsMode::Subdomain];

    /// the value on the command line and in the settings, `domain` or `subdomain`
    pub fn as_str(self) -> &'static str {
        match self {
            DnsMode::Domain => "domain",
            DnsMode::Subdomain => "subdomain",
        }
    }

    pub fn parse(value: &str) -> Option<DnsMode> {
        DnsMode::ALL.into_iter().find(|mode| mode.as_str() == value)
    }
}

impl fmt::Display for DnsMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
