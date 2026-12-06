//! the images of SAK on ghcr.io and their cosign signatures: the tools and the canary sakadmin runs,
//! the backend and the ingress the server runs. Each is pulled by the digest of its tag after the
//! signature of that digest is verified: signed keyless by the workflow at the tag of the release
//! (`<version>`, `<version>-rc`) or at main (`latest`) (`mise run image:sign`). The sigstore bundle
//! is next to the digest in the registry (cosign 3: an index tagged `sha256-<hex>`, ghcr.io has no
//! referrers api), checked offline against the trusted root built into sakadmin, as the zip of an
//! update is (`sak_desktop_shared::sigstore`, which has the signer, the check and the client).
//! The signed statement names the image (`ghcr.io/pellepelster/<name>`, its annotation `image`),
//! so the signed digest of one image under the tag of another is refused (SC-7).
//! A tag no workflow pushes (set with SAK_DOCKER_IMAGE_TAG) has no signer: pulled by tag, unchecked

use reqwest::Client;
use rust_i18n::t;
use sak_desktop_shared::errors::with_causes;
use sak_desktop_shared::sigstore::{self, Identity, SIGNER_ISSUER, Signed};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const REGISTRY: &str = "ghcr.io";
const OWNER: &str = "pellepelster";

/// the media type of a bundle of sigstore, the artifact type of the manifests of the signatures
const BUNDLE: &str = "application/vnd.dev.sigstore.bundle.v0.3+json";
const MANIFESTS: &str = "application/vnd.oci.image.index.v1+json, \
     application/vnd.docker.distribution.manifest.list.v2+json, \
     application/vnd.oci.image.manifest.v1+json, \
     application/vnd.docker.distribution.manifest.v2+json";

/// the tools of sakadmin (sak-admin-cli/Dockerfile)
pub const TOOLS: &str = "sak-admin-cli-tools";
/// the small image that proves a container runtime (sak-admin-cli/canary)
pub const CANARY: &str = "sak-admin-cli-docker-canary";
pub const BACKEND: &str = "sak-backend";
pub const INGRESS: &str = "sak-ingress";

/// `ghcr.io/pellepelster/<name>:<tag>`
pub fn tagged(name: &str, tag: &str) -> String {
    format!("{REGISTRY}/{OWNER}/{name}:{tag}")
}

/// the identity that signs the images of `tag`: the workflow at the tag of its version for
/// `<version>` and `<version>-rc`, at main for `latest`; none for a tag no workflow pushes
fn signer(tag: &str) -> Option<String> {
    if tag == "latest" {
        return Some(sigstore::signer_at_branch("main"));
    }
    let version = Version::parse(tag.strip_suffix("-rc").unwrap_or(tag)).ok()?;
    // a version of its own with -rc, e.g. 1.2.3-rc.1, is no tag of the workflow
    version
        .pre
        .is_empty()
        .then(|| sigstore::signer_at_tag(&version))
}

/// the image `name` of the tag of sakadmin (`core::image_tag`) as it is pulled and run:
/// `ghcr.io/pellepelster/<name>@sha256:…` after its signature is verified, by tag for a tag without
/// a signer. Verified once per image and run of sakadmin
pub fn reference(name: &str) -> Result<String, String> {
    static VERIFIED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    let tag = crate::core::image_tag();
    let Some(signer) = signer(tag) else {
        return Ok(tagged(name, tag));
    };
    if let Some(reference) = VERIFIED
        .lock()
        .ok()
        .and_then(|verified| verified.as_ref()?.get(name).cloned())
    {
        return Ok(reference);
    }
    let registry = Registry::ghcr();
    let reference = crate::core::runtime::block_on(registry.verified(name, tag, &signer))?;
    if let Ok(mut verified) = VERIFIED.lock() {
        verified
            .get_or_insert_with(HashMap::new)
            .insert(name.to_string(), reference.clone());
    }
    Ok(reference)
}

/// the registry, for the tests a mock server over plain http
struct Registry {
    url: String,
    host: String,
    https_only: bool,
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

#[derive(Deserialize)]
struct Index {
    #[serde(default)]
    manifests: Vec<Descriptor>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    layers: Vec<Descriptor>,
}

#[derive(Deserialize)]
struct Descriptor {
    #[serde(rename = "mediaType", default)]
    media_type: String,
    #[serde(rename = "artifactType", default)]
    artifact_type: String,
    digest: String,
}

impl Registry {
    fn ghcr() -> Self {
        Registry {
            url: format!("https://{REGISTRY}"),
            host: REGISTRY.to_string(),
            https_only: true,
        }
    }

    /// the digest of `<name>:<tag>` and a signature of it by `signer`, the image by its digest
    async fn verified(&self, name: &str, tag: &str, signer: &str) -> Result<String, String> {
        let image = tagged(name, tag);
        let repository = format!("{OWNER}/{name}");
        let client = client(self.https_only)?;
        let token = self.token(&client, &repository).await?;
        let digest = self.digest(&client, &token, &repository, tag).await?;
        let bundles = self.bundles(&client, &token, &repository, &digest).await?;
        if bundles.is_empty() {
            return Err(t!("common.images.not_signed", image = image).to_string());
        }
        // one signature by the signer of this image is enough, others may be there: each bundle
        // signs the digest (an in-toto statement whose subject is the digest, with the annotation of
        // the image)
        let named = format!("{REGISTRY}/{repository}");
        let mut errors = Vec::new();
        for bundle in &bundles {
            let identity = Identity::Uri(signer.to_string());
            match sigstore::verify(Signed::Sha256(&digest), bundle, identity, SIGNER_ISSUER)
                .and_then(|()| annotated(bundle, &digest, &named))
            {
                Ok(()) => return Ok(format!("{named}@{digest}")),
                Err(error) => errors.push(error),
            }
        }
        Err(t!(
            "common.images.signature_invalid",
            image = image,
            signer = signer,
            error = errors.join("; ")
        )
        .to_string())
    }

    /// an anonymous token to pull the repository
    async fn token(&self, client: &Client, repository: &str) -> Result<String, String> {
        let url = format!(
            "{}/token?scope=repository:{repository}:pull&service={}",
            self.url, self.host
        );
        let token: Token = read_json(get(client, &url, None, None).await?, &url).await?;
        Ok(token.token)
    }

    /// the digest of the manifest of the tag, the index of all its platforms
    async fn digest(
        &self,
        client: &Client,
        token: &str,
        repository: &str,
        tag: &str,
    ) -> Result<String, String> {
        let url = format!("{}/v2/{repository}/manifests/{tag}", self.url);
        let response = client
            .head(&url)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, MANIFESTS)
            .send()
            .await
            .map_err(|error| unreachable(&url, &error))?;
        let response = answered(response, &url)?;
        let digest = response
            .headers()
            .get("docker-content-digest")
            .and_then(|digest| digest.to_str().ok())
            .unwrap_or_default()
            .to_string();
        if !is_sha256(&digest) {
            return Err(unreadable(&url, &format!("digest {digest:?}")));
        }
        Ok(digest)
    }

    /// the bundles of the signatures of `digest`: the manifests of the index `sha256-<hex>` with
    /// the artifact type of a bundle, each with the bundle as its layer; none without the index
    async fn bundles(
        &self,
        client: &Client,
        token: &str,
        repository: &str,
        digest: &str,
    ) -> Result<Vec<Vec<u8>>, String> {
        let manifests =
            |reference: &str| format!("{}/v2/{repository}/manifests/{reference}", self.url);
        let url = manifests(&digest.replace(':', "-"));
        let response = get(client, &url, Some(token), Some(MANIFESTS)).await;
        let index: Index = match response {
            Ok(response) => read_json(response, &url).await?,
            Err(Missing(_)) => return Ok(Vec::new()),
            Err(Failed(error)) => return Err(error),
        };
        let mut bundles = Vec::new();
        for signature in index
            .manifests
            .iter()
            .filter(|manifest| manifest.artifact_type == BUNDLE)
        {
            let url = manifests(&signature.digest);
            let manifest: Manifest =
                read_json(get(client, &url, Some(token), Some(MANIFESTS)).await?, &url).await?;
            for layer in manifest
                .layers
                .iter()
                .filter(|layer| layer.media_type == BUNDLE)
            {
                let url = format!("{}/v2/{repository}/blobs/{}", self.url, layer.digest);
                let bytes = get(client, &url, Some(token), None)
                    .await?
                    .bytes()
                    .await
                    .map_err(|error| unreachable(&url, &error))?;
                // the registry answers the blob of the digest asked for, or it is no bundle of it
                if format!(
                    "sha256:{}",
                    sak_desktop_shared::encoding::hex(&Sha256::digest(&bytes))
                ) == layer.digest
                {
                    bundles.push(bytes.to_vec());
                }
            }
        }
        Ok(bundles)
    }
}

/// the statement `bundle` signs names `image` for `digest`: its subject of the digest has the
/// annotation `image` (`cosign sign -a image=<image>`, `mise run image:sign`). Only for a bundle
/// `sigstore::verify` accepted, so the payload read here is the one that is signed. An image signed
/// without the annotation is refused: sakadmin pulls only the images of its own release (or of main
/// for `latest`), all signed by a workflow that adds it
fn annotated(bundle: &[u8], digest: &str, image: &str) -> Result<(), String> {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    let unreadable =
        |error: &dyn std::fmt::Display| format!("the signed statement is unreadable: {error}");
    let bundle: serde_json::Value = serde_json::from_slice(bundle).map_err(|e| unreadable(&e))?;
    let payload = bundle["dsseEnvelope"]["payload"]
        .as_str()
        .ok_or_else(|| unreadable(&"no payload"))?;
    let statement: serde_json::Value = STANDARD
        .decode(payload)
        .map_err(|e| unreadable(&e))
        .and_then(|json| serde_json::from_slice(&json).map_err(|e| unreadable(&e)))?;
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    let named = statement["subject"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|subject| subject["digest"]["sha256"].as_str() == Some(hex))
        .find_map(|subject| subject["annotations"]["image"].as_str());
    match named {
        Some(named) if named == image => Ok(()),
        Some(named) => Err(format!("the signature is for {named}, not for {image}")),
        None => Err(format!("the signature does not name the image {image}")),
    }
}

/// why a request answered nothing: the registry has nothing at the url, or it failed
enum Fetch {
    Missing(String),
    Failed(String),
}
use Fetch::{Failed, Missing};

impl From<Fetch> for String {
    fn from(fetch: Fetch) -> Self {
        match fetch {
            Missing(url) => t!(
                "common.images.failed",
                url = url,
                status = reqwest::StatusCode::NOT_FOUND.to_string()
            )
            .to_string(),
            Failed(error) => error,
        }
    }
}

async fn get(
    client: &Client,
    url: &str,
    token: Option<&str>,
    accept: Option<&str>,
) -> Result<reqwest::Response, Fetch> {
    let mut request = client.get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    if let Some(accept) = accept {
        request = request.header(reqwest::header::ACCEPT, accept);
    }
    let response = request
        .send()
        .await
        .map_err(|error| Failed(unreachable(url, &error)))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(Missing(url.to_string()));
    }
    answered(response, url).map_err(Failed)
}

fn answered(response: reqwest::Response, url: &str) -> Result<reqwest::Response, String> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(t!(
            "common.images.failed",
            url = url,
            status = response.status().to_string()
        )
        .to_string())
    }
}

async fn read_json<T: for<'de> Deserialize<'de>>(
    response: reqwest::Response,
    url: &str,
) -> Result<T, String> {
    response
        .json()
        .await
        .map_err(|error| unreadable(url, &with_causes(&error)))
}

fn unreachable(url: &str, error: &reqwest::Error) -> String {
    t!(
        "common.images.unreachable",
        url = url,
        error = with_causes(error)
    )
    .to_string()
}

fn unreadable(url: &str, error: &str) -> String {
    t!("common.images.unreadable", url = url, error = error).to_string()
}

fn is_sha256(digest: &str) -> bool {
    digest
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// https only (plain http for the tests), redirects only to ghcr.io and the storage of github,
/// where ghcr.io sends a blob
fn client(https_only: bool) -> Result<Client, String> {
    sigstore::github_client(
        &format!("sakadmin/{}", crate::core::VERSION),
        Duration::from_secs(60),
        https_only,
        |host| host == REGISTRY || host.ends_with(".githubusercontent.com"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// an attestation that a workflow on github signed keyless, of the sha-256 of a package (from
    /// the tests of sigstore-verify, Apache-2.0): signed as an image is, a statement of in-toto
    /// whose subject is the digest
    const BUNDLE_JSON: &[u8] = include_bytes!("testdata/conda-attestation.sigstore.json");
    const SIGNED: &str = "sha256:54303491a8418fbed24344b513546182c29b43bf282ceb433af65e2299f9271f";
    const SIGNER: &str = "https://github.com/prefix-dev/sigstore-example/.github/workflows/action.yaml@refs/heads/main";

    #[test]
    fn the_images_of_a_tag_are_signed_by_the_workflow_at_its_ref() {
        let workflow = "https://github.com/pellepelster/swiss-army-knife/.github/workflows/swiss-army-knife.yml";
        assert_eq!(
            signer("latest"),
            Some(format!("{workflow}@refs/heads/main"))
        );
        assert_eq!(
            signer("1.2.3"),
            Some(format!("{workflow}@refs/tags/v1.2.3"))
        );
        assert_eq!(
            signer("1.2.3-rc"),
            Some(format!("{workflow}@refs/tags/v1.2.3"))
        );
        // no workflow pushes these
        for tag in ["latest-rc", "1.2.3-rc.1", "0f3c9a1b2c3d", "v1.2.3", ""] {
            assert_eq!(signer(tag), None, "{tag}");
        }
        assert_eq!(
            tagged(TOOLS, "1.2.3"),
            "ghcr.io/pellepelster/sak-admin-cli-tools:1.2.3"
        );
    }

    #[test]
    fn a_signature_is_verified_for_its_digest_and_its_signer() {
        let check = |digest: &str, bundle: &[u8], signer: &str, issuer: &str| {
            sigstore::verify(
                Signed::Sha256(digest),
                bundle,
                Identity::Uri(signer.to_string()),
                issuer,
            )
        };
        assert_eq!(check(SIGNED, BUNDLE_JSON, SIGNER, SIGNER_ISSUER), Ok(()));
        // another digest, another signer, another issuer, no bundle
        let other = format!("sha256:{}", "0".repeat(64));
        assert!(check(&other, BUNDLE_JSON, SIGNER, SIGNER_ISSUER).is_err());
        let main = sigstore::signer_at_branch("main");
        assert!(check(SIGNED, BUNDLE_JSON, &main, SIGNER_ISSUER).is_err());
        assert!(check(SIGNED, BUNDLE_JSON, SIGNER, "https://accounts.google.com").is_err());
        assert!(check(SIGNED, b"{}", SIGNER, SIGNER_ISSUER).is_err());
    }

    fn sha256(bytes: &[u8]) -> String {
        format!(
            "sha256:{}",
            sak_desktop_shared::encoding::hex(&Sha256::digest(bytes))
        )
    }

    /// a registry with the image `<name>:<tag>` of the digest `SIGNED` and `bundle` as its
    /// signature, or no signature at all
    async fn registry(bundle: Option<&[u8]>) -> MockServer {
        let server = MockServer::start().await;
        let repository = "/v2/pellepelster/sak-backend";
        Mock::given(method("GET"))
            .and(path("/token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"token": "anonymous"})),
            )
            .mount(&server)
            .await;
        Mock::given(method("HEAD"))
            .and(path(format!("{repository}/manifests/1.2.3")))
            .respond_with(ResponseTemplate::new(200).insert_header("docker-content-digest", SIGNED))
            .mount(&server)
            .await;
        if let Some(bundle) = bundle {
            let blob = sha256(bundle);
            let manifest = serde_json::json!({
                "schemaVersion": 2,
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "artifactType": BUNDLE,
                "layers": [{ "mediaType": BUNDLE, "digest": blob, "size": bundle.len() }],
            });
            let manifest_digest = sha256(manifest.to_string().as_bytes());
            Mock::given(method("GET"))
                .and(path(format!("{repository}/manifests/{}", SIGNED.replace(':', "-"))))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "schemaVersion": 2,
                    "mediaType": "application/vnd.oci.image.index.v1+json",
                    "manifests": [
                        { "mediaType": "application/vnd.oci.image.manifest.v1+json", "artifactType": "application/vnd.example.other", "digest": format!("sha256:{}", "1".repeat(64)) },
                        { "mediaType": "application/vnd.oci.image.manifest.v1+json", "artifactType": BUNDLE, "digest": manifest_digest },
                    ],
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("{repository}/manifests/{manifest_digest}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(manifest))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("{repository}/blobs/{blob}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bundle.to_vec()))
                .mount(&server)
                .await;
        }
        server
    }

    fn mock(server: &MockServer) -> Registry {
        Registry {
            url: server.uri(),
            host: "ghcr.io".to_string(),
            https_only: false,
        }
    }

    /// a bundle whose signed statement has the subject `digest` with `annotations`; its signature
    /// is not checked by `annotated`
    fn statement(digest: &str, annotations: serde_json::Value) -> Vec<u8> {
        use base64::Engine;
        let statement = serde_json::json!({
            "_type": "https://in-toto.io/Statement/v1",
            "subject": [{
                "digest": { "sha256": digest.strip_prefix("sha256:").unwrap() },
                "annotations": annotations,
            }],
            "predicateType": "https://sigstore.dev/cosign/sign/v1",
            "predicate": {},
        });
        serde_json::json!({ "dsseEnvelope": {
            "payloadType": "application/vnd.in-toto+json",
            "payload": base64::engine::general_purpose::STANDARD.encode(statement.to_string()),
        }})
        .to_string()
        .into_bytes()
    }

    #[test]
    fn a_signature_names_its_image() {
        let backend = "ghcr.io/pellepelster/sak-backend";
        let signed = |annotations| statement(SIGNED, annotations);
        assert_eq!(
            annotated(
                &signed(serde_json::json!({ "image": backend })),
                SIGNED,
                backend
            ),
            Ok(())
        );
        // the signed digest of another image under this name
        let tools = "ghcr.io/pellepelster/sak-admin-cli-tools";
        assert_eq!(
            annotated(
                &signed(serde_json::json!({ "image": backend })),
                SIGNED,
                tools
            ),
            Err(format!("the signature is for {backend}, not for {tools}"))
        );
        // signed without the annotation (before SC-7), or with it for another digest
        let unnamed = Err(format!("the signature does not name the image {backend}"));
        assert_eq!(
            annotated(&signed(serde_json::json!({})), SIGNED, backend),
            unnamed
        );
        assert_eq!(annotated(BUNDLE_JSON, SIGNED, backend), unnamed);
        let other = format!("sha256:{}", "0".repeat(64));
        assert_eq!(
            annotated(
                &statement(&other, serde_json::json!({ "image": backend })),
                SIGNED,
                backend
            ),
            unnamed
        );
        assert!(annotated(b"{}", SIGNED, backend).is_err());
        assert!(annotated(b"not json", SIGNED, backend).is_err());
    }

    #[tokio::test]
    async fn a_signature_that_does_not_name_the_image_is_refused() {
        // signed validly by the signer, but without the annotation of the image
        let server = registry(Some(BUNDLE_JSON)).await;
        let error = mock(&server)
            .verified(BACKEND, "1.2.3", SIGNER)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            format!(
                "ghcr.io/pellepelster/sak-backend:1.2.3 is not signed by {SIGNER}, sakadmin does \
                 not pull it: the signature does not name the image ghcr.io/pellepelster/sak-backend"
            )
        );
    }

    #[tokio::test]
    async fn an_image_without_the_signature_of_its_signer_is_refused() {
        let main = sigstore::signer_at_branch("main");
        let server = registry(Some(BUNDLE_JSON)).await;
        let error = mock(&server)
            .verified(BACKEND, "1.2.3", &main)
            .await
            .unwrap_err();
        assert!(
            error.starts_with("ghcr.io/pellepelster/sak-backend:1.2.3 is not signed by "),
            "{error}"
        );
        let unsigned = registry(None).await;
        let error = mock(&unsigned)
            .verified(BACKEND, "1.2.3", SIGNER)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            "ghcr.io/pellepelster/sak-backend:1.2.3 has no signature, sakadmin does not pull it."
        );
        let broken = registry(Some(b"not a bundle")).await;
        assert!(
            mock(&broken)
                .verified(BACKEND, "1.2.3", SIGNER)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_tag_the_registry_does_not_know_says_so() {
        let server = registry(None).await;
        let error = mock(&server)
            .verified(BACKEND, "9.9.9", SIGNER)
            .await
            .unwrap_err();
        assert!(error.contains("404"), "{error}");
    }

    #[test]
    fn a_digest_is_a_sha_256() {
        assert!(is_sha256(SIGNED));
        assert!(!is_sha256("sha256:abc"));
        assert!(!is_sha256(&format!("sha512:{}", "0".repeat(64))));
    }
}
