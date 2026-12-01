//! the providers sakadmin creates resources at, each with the api token it is used with

pub mod hetzner;

use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Mutex;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderType {
    Hetzner,
}

impl ProviderType {
    pub const ALL: &[ProviderType] = &[ProviderType::Hetzner];

    // the product names, they are not translated
    pub fn name(self) -> &'static str {
        match self {
            ProviderType::Hetzner => "Hetzner Cloud",
        }
    }

    // below ui/
    fn logo(self) -> &'static str {
        match self {
            ProviderType::Hetzner => "theme/images/providers/hetzner.svg",
        }
    }

    fn token_hint(self) -> String {
        match self {
            ProviderType::Hetzner => t!("common.providers.hetzner.token_hint").to_string(),
        }
    }

    /// the environment variable of the token on startup, the one the tools of the provider use
    pub fn token_variable(self) -> &'static str {
        match self {
            ProviderType::Hetzner => "HCLOUD_TOKEN",
        }
    }

    /// a token is only valid when it can create resources, checked by creating and deleting one
    pub async fn validate(self, token: &str) -> Result<(), String> {
        match self {
            ProviderType::Hetzner => {
                hetzner::validate(&sak_cloud::hetzner::api::HetznerApi::new(token)).await
            }
        }
    }

    pub(crate) fn response(self) -> ProviderTypeResponse {
        ProviderTypeResponse {
            id: self,
            name: self.name(),
            logo: self.logo(),
            token_hint: self.token_hint(),
        }
    }
}

/// the tokens of the providers, each wiped when its copy goes (SEC-24)
pub type Tokens = Vec<(ProviderType, Zeroizing<String>)>;

struct ProviderToken {
    provider: ProviderType,
    token: Zeroizing<String>,
}

// the token never shows up in a log or a panic message
impl fmt::Debug for ProviderToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderToken")
            .field("provider", &self.provider)
            .field("token", &mask(&self.token))
            .finish()
    }
}

/// the valid tokens, held in memory as long as sakadmin runs; they never go back to the ui,
/// only masked
#[derive(Debug, Default)]
pub struct ProviderTokens(Mutex<Vec<ProviderToken>>);

impl ProviderTokens {
    pub fn add(
        &self,
        provider: ProviderType,
        token: &str,
    ) -> Result<ProviderTokenResponse, String> {
        let mut tokens = self.0.lock().map_err(|e| e.to_string())?;
        if tokens
            .iter()
            .any(|known| known.provider == provider && known.token.as_str() == token)
        {
            return Err(t!("common.providers.duplicate").to_string());
        }
        let token = ProviderToken {
            provider,
            token: Zeroizing::new(token.to_string()),
        };
        let response = ProviderTokenResponse::of(&token);
        tokens.push(token);
        Ok(response)
    }

    /// a token the checks found, e.g. the one of `HCLOUD_TOKEN`: one that is known is no error, as
    /// the page can load, and check, again
    pub fn add_found(&self, provider: ProviderType, token: &str) -> Result<(), String> {
        if self
            .tokens()
            .iter()
            .any(|(p, t)| *p == provider && t.as_str() == token)
        {
            return Ok(());
        }
        self.add(provider, token).map(|_| ())
    }

    pub fn list(&self) -> Vec<ProviderTokenResponse> {
        self.0
            .lock()
            .map(|tokens| tokens.iter().map(ProviderTokenResponse::of).collect())
            .unwrap_or_default()
    }

    /// the tokens themselves, for the calls to the providers
    pub fn tokens(&self) -> Tokens {
        self.0
            .lock()
            .map(|tokens| {
                tokens
                    .iter()
                    .map(|token| (token.provider, token.token.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.0
            .lock()
            .map(|tokens| tokens.is_empty())
            .unwrap_or(true)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTypeResponse {
    id: ProviderType,
    pub(crate) name: &'static str,
    logo: &'static str,
    token_hint: String,
}

#[derive(Debug, Serialize)]
pub struct ProviderTokenResponse {
    provider: ProviderTypeResponse,
    // masked, the first characters only
    token: String,
}

impl ProviderTokenResponse {
    fn of(token: &ProviderToken) -> Self {
        Self {
            provider: token.provider.response(),
            token: mask(&token.token),
        }
    }
}

// the first 4 characters and a fixed number of stars, the length of the token stays hidden;
// a token too short to keep most of it hidden is shown as stars only
fn mask(token: &str) -> String {
    const SHOWN: usize = 4;
    if token.chars().count() <= 2 * SHOWN {
        return "****".to_string();
    }
    format!("{}****", token.chars().take(SHOWN).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz";

    #[test]
    fn a_token_shows_its_first_4_characters_only() {
        assert_eq!(mask(TOKEN), "abcd****");
    }

    #[test]
    fn a_short_token_shows_nothing() {
        assert_eq!(mask("abcdefgh"), "****");
    }

    #[test]
    fn the_tokens_are_listed_masked() {
        let tokens = ProviderTokens::default();
        tokens.add(ProviderType::Hetzner, TOKEN).unwrap();
        let list = serde_json::to_string(&tokens.list()).unwrap();
        assert!(list.contains("\"token\":\"abcd****\""), "{list}");
        assert!(list.contains("\"name\":\"Hetzner Cloud\""), "{list}");
        assert!(!list.contains(TOKEN), "{list}");
        assert!(!format!("{tokens:?}").contains(TOKEN));
    }

    #[test]
    fn a_token_the_checks_find_again_is_no_error_and_there_once() {
        let tokens = ProviderTokens::default();
        for _ in 0..2 {
            assert_eq!(tokens.add_found(ProviderType::Hetzner, TOKEN), Ok(()));
        }
        assert_eq!(tokens.list().len(), 1);
        // typed again it still is one
        assert!(tokens.add(ProviderType::Hetzner, TOKEN).is_err());
    }

    #[test]
    fn a_token_is_added_once() {
        let tokens = ProviderTokens::default();
        tokens.add(ProviderType::Hetzner, TOKEN).unwrap();
        assert_eq!(
            tokens.add(ProviderType::Hetzner, TOKEN).unwrap_err(),
            "This token was already added."
        );
    }
}
