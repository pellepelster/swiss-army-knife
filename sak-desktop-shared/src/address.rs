//! the address of a SAK instance as the user types it

use crate::session::LoginError;
use url::{Host, Url};

/// the address of a SAK instance, the origin of its web app: https, or http on the loopback for
/// the development
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address(Url);

impl Address {
    /// `sak.example.org` and `https://sak.example.org/notes` are `https://sak.example.org/`; a
    /// login in it is refused
    pub fn parse(text: &str) -> Result<Address, LoginError> {
        // http only in a build of the development, as the debug build of the android apps
        Address::parse_with(text, cfg!(debug_assertions))
    }

    /// `parse`, with http on the loopback (e.g. `localhost:4200` of local:run) only when `http`
    pub fn parse_with(text: &str, http: bool) -> Result<Address, LoginError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(LoginError::InvalidAddress);
        }
        // without a scheme https, http for the loopback (e.g. localhost:4200 of local:run)
        let text = if text.contains("://") {
            text.to_string()
        } else if http
            && ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
                text == *host
                    || text.starts_with(&format!("{host}:"))
                    || text.starts_with(&format!("{host}/"))
            })
        {
            format!("http://{text}")
        } else {
            format!("https://{text}")
        };
        let mut url = Url::parse(&text).map_err(|_| LoginError::InvalidAddress)?;
        let loopback = match url.host() {
            Some(Host::Domain(domain)) => domain == "localhost",
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => return Err(LoginError::InvalidAddress),
        };
        if !secure(&url, http && loopback) || !url.username().is_empty() || url.password().is_some()
        {
            return Err(LoginError::InvalidAddress);
        }
        url.set_path("/");
        url.set_query(None);
        url.set_fragment(None);
        Ok(Address(url))
    }

    /// an address of the development, which `parse` takes on the loopback only; its api may be
    /// http too
    pub(crate) fn http(&self) -> bool {
        self.0.scheme() == "http"
    }

    /// `https://sak.example.org/`
    /// its host, with the port when it has one of its own: `sak.example.org`, `localhost:4200`
    pub fn host(&self) -> &str {
        let text = self.0.as_str();
        let host = text.split_once("://").map_or(text, |(_, host)| host);
        host.trim_end_matches('/')
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub(crate) fn join(&self, path: &str) -> Url {
        self.0.join(path).expect("a path below the address")
    }
}

/// https, or http where the development may have it
pub(crate) fn secure(url: &Url, http: bool) -> bool {
    url.scheme() == "https" || (url.scheme() == "http" && http)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_has_a_port_of_its_own_and_nothing_else() {
        for (address, host) in [
            ("https://sak.example.org/notes", "sak.example.org"),
            ("sak.example.org:8443", "sak.example.org:8443"),
            ("http://localhost:8080/", "localhost:8080"),
        ] {
            assert_eq!(Address::parse_with(address, true).unwrap().host(), host);
        }
    }

    #[test]
    fn an_address_is_the_origin_of_a_sak_instance() {
        assert_eq!(
            Address::parse_with(" sak.example.org ", true)
                .unwrap()
                .as_str(),
            "https://sak.example.org/"
        );
        assert_eq!(
            Address::parse_with("https://sak.example.org/", true)
                .unwrap()
                .as_str(),
            "https://sak.example.org/"
        );
        assert_eq!(
            Address::parse_with("https://sak.example.org/notes?a=b#c", true)
                .unwrap()
                .as_str(),
            "https://sak.example.org/"
        );
        assert_eq!(
            Address::parse_with("localhost:4200", true)
                .unwrap()
                .as_str(),
            "http://localhost:4200/"
        );
        assert_eq!(
            Address::parse_with("http://localhost:4200", true)
                .unwrap()
                .as_str(),
            "http://localhost:4200/"
        );
        assert_eq!(
            Address::parse_with("http://127.0.0.1:8080", true)
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8080/"
        );
        for refused in [
            "",
            "http://sak.example.org",
            "ftp://sak.example.org",
            "https://anna@sak.example.org",
            "https://",
        ] {
            assert_eq!(
                Address::parse_with(refused, true),
                Err(LoginError::InvalidAddress),
                "{refused}"
            );
        }
    }

    #[test]
    fn http_is_for_the_loopback_of_a_development_build_only() {
        for address in [
            "localhost:4200",
            "http://localhost:4200",
            "http://127.0.0.1:8080",
            "http://[::1]:8080",
        ] {
            assert!(Address::parse_with(address, true).is_ok(), "{address}");
        }
        // a release: https, also on the loopback
        assert_eq!(
            Address::parse_with("http://localhost:4200", false),
            Err(LoginError::InvalidAddress)
        );
        assert_eq!(
            Address::parse_with("http://127.0.0.1:8080", false),
            Err(LoginError::InvalidAddress)
        );
        assert_eq!(
            Address::parse_with("localhost:4200", false)
                .unwrap()
                .as_str(),
            "https://localhost:4200/"
        );
        assert!(!Address::parse_with("localhost:4200", false).unwrap().http());
        // never for another host
        assert_eq!(
            Address::parse_with("http://sak.example.org", true),
            Err(LoginError::InvalidAddress)
        );
    }
}
