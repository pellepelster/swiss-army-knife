//! the body of an answer of a SAK instance, read up to a limit: the server does not decide how much
//! a desktop app reads (SEC-61). A `Content-Length` above the limit is refused before the body is
//! read, a body that goes past it while it comes is cut off there

use rust_i18n::t;
use serde::de::DeserializeOwned;

/// an answer of a few fields: the sign-in (`.well-known/sak.json`, the exchange, `who-am-i`) and
/// the settings of a deployment. Each is below 1 KiB
pub const SMALL_JSON: usize = 64 * 1024;

/// an answer of the api, e.g. a page of a list (API-2): at most 100 items. An item is mostly below
/// 2 KiB, the largest one, a backup plan of 100 paths of 4 KiB and 64 KiB of excludes, is about
/// 0.5 MiB; this is more than 30 of those
pub const API_JSON: usize = 16 * 1024 * 1024;

/// why a body was not read
#[derive(Debug)]
pub enum BodyError {
    /// it is larger than `limit` bytes
    TooLarge { limit: usize },
    /// the connection failed while it came
    Read(reqwest::Error),
    /// it is not the json expected
    Json(serde_json::Error),
}

impl std::fmt::Display for BodyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BodyError::TooLarge { limit } => {
                f.write_str(&t!("common.body.too_large", max = limit / 1024))
            }
            BodyError::Read(error) => f.write_str(&crate::errors::with_causes(error)),
            BodyError::Json(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BodyError {}

/// with its causes; without the url, it names only the address the user typed anyway
impl From<reqwest::Error> for BodyError {
    fn from(error: reqwest::Error) -> Self {
        BodyError::Read(error.without_url())
    }
}

/// the body of `response`, at most `limit` bytes
pub async fn bytes(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, BodyError> {
    let announced = response.content_length();
    if announced.is_some_and(|length| length > limit as u64) {
        return Err(BodyError::TooLarge { limit });
    }
    let mut body = Vec::with_capacity(announced.map_or(0, |length| length as usize));
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            return Err(BodyError::TooLarge { limit });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// the body of `response` as `T`, at most `limit` bytes
pub async fn json<T: DeserializeOwned>(
    response: reqwest::Response,
    limit: usize,
) -> Result<T, BodyError> {
    serde_json::from_slice(&bytes(response, limit).await?).map_err(BodyError::Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// the answer of a server that sends `body` with its `Content-Length`
    async fn with_length(body: &[u8]) -> (MockServer, reqwest::Response) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .mount(&server)
            .await;
        let response = reqwest::get(server.uri()).await.unwrap();
        (server, response)
    }

    /// the answer of a server that sends `chunks` of `size` bytes without a `Content-Length`, in
    /// chunks of http/1.1, and counts what it could send
    fn chunked(chunks: usize, size: usize) -> (String, std::thread::JoinHandle<usize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .unwrap();
            let chunk = vec![b'x'; size];
            let mut sent = 0;
            for _ in 0..chunks {
                let header = format!("{size:x}\r\n");
                if stream.write_all(header.as_bytes()).is_err()
                    || stream.write_all(&chunk).is_err()
                    || stream.write_all(b"\r\n").is_err()
                {
                    break;
                }
                sent += 1;
            }
            let _ = stream.write_all(b"0\r\n\r\n");
            sent
        });
        (url, server)
    }

    /// what the server sent, while the runtime goes on with the connection
    async fn joined(server: std::thread::JoinHandle<usize>) -> usize {
        tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_body_within_the_limit_is_read_whole() {
        let (_server, response) = with_length(br#"{"api":"x"}"#).await;
        let value: serde_json::Value = json(response, 11).await.unwrap();
        assert_eq!(value, serde_json::json!({ "api": "x" }));
    }

    #[tokio::test]
    async fn a_content_length_above_the_limit_is_refused_before_the_body() {
        let (_server, response) = with_length(&[b'x'; 2049]).await;
        let error = bytes(response, 2048).await.unwrap_err();
        assert!(
            matches!(error, BodyError::TooLarge { limit: 2048 }),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            "The answer is larger than 2 KiB. The app reads no more than that."
        );
    }

    #[tokio::test]
    async fn a_body_without_a_length_is_cut_off_at_the_limit() {
        // 64 MiB announced by nobody; the read stops after 16 KiB
        let (url, server) = chunked(4096, 16 * 1024);
        let response = reqwest::get(&url).await.unwrap();
        assert_eq!(response.content_length(), None);
        let error = bytes(response, 16 * 1024).await.unwrap_err();
        assert!(matches!(error, BodyError::TooLarge { .. }), "{error:?}");
        // the connection is closed, the server could not send it all
        assert!(joined(server).await < 4096);

        let (url, server) = chunked(4, 1024);
        let response = reqwest::get(&url).await.unwrap();
        assert_eq!(bytes(response, 4096).await.unwrap(), vec![b'x'; 4096]);
        assert_eq!(joined(server).await, 4);
    }

    #[tokio::test]
    async fn a_body_that_is_not_the_json_says_so() {
        let (_server, response) = with_length(b"<html>").await;
        let error = json::<serde_json::Value>(response, SMALL_JSON)
            .await
            .unwrap_err();
        assert!(matches!(error, BodyError::Json(_)), "{error:?}");
    }
}
