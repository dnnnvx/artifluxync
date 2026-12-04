//! Downloads a Flux artifact and checks it against the digest from its status.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use sha2::{Digest as _, Sha256};

/// A SHA-256 digest, as `status.artifact.digest` spells it: `sha256:<64 lowercase hex>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest([u8; 32]);

impl FromStr for Digest {
    type Err = FetchError;

    fn from_str(s: &str) -> Result<Self, FetchError> {
        let bad = || FetchError::BadDigest(s.to_owned());
        let hex = s.strip_prefix("sha256:").ok_or_else(bad)?.as_bytes();
        if hex.len() != 64 {
            return Err(bad());
        }
        let mut bytes = [0; 32];
        // Length checked above, so there is no remainder.
        let (pairs, _) = hex.as_chunks::<2>();
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            let (high, low) = nibble(*high).zip(nibble(*low)).ok_or_else(bad)?;
            *byte = high << 4 | low;
        }
        Ok(Self(bytes))
    }
}

// Not u8::from_str_radix: it accepts a leading '+'.
fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sha256:")?;
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("digest {0:?} is not sha256:<64 lowercase hex>")]
    BadDigest(String),
    #[error("request: {0}")]
    Http(#[from] reqwest::Error),
    #[error("server answered {0}")]
    Status(StatusCode),
    #[error("artifact is larger than {0} bytes")]
    TooLarge(u64),
    #[error("digest mismatch: expected {expected}, got {actual}")]
    Mismatch { expected: Digest, actual: Digest },
}

pub fn client() -> reqwest::Result<Client> {
    Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        // Only source-controller serves artifacts: a redirect could only lead somewhere else.
        .redirect(Policy::none())
        .build()
}

/// The digest comes from the API server over TLS, the bytes over plain HTTP: a match
/// proves these are the bytes source-controller archived (integrity). It says nothing
/// about the repo's content being safe, which is why `unpack` still distrusts it.
pub fn verify(bytes: &[u8], expected: &Digest) -> Result<(), FetchError> {
    let actual = Digest(Sha256::digest(bytes).into());
    if actual == *expected {
        Ok(())
    } else {
        Err(FetchError::Mismatch {
            expected: expected.clone(),
            actual,
        })
    }
}

/// Downloads `url` into memory, stopping once it passes `max_bytes`, and verifies it.
pub async fn fetch(
    client: &Client,
    url: &str,
    expected: &Digest,
    max_bytes: u64,
) -> Result<Vec<u8>, FetchError> {
    let mut response = client.get(url).send().await?;
    // Checked by hand: error_for_status() lets the 3xx through that Policy::none() leaves.
    if !response.status().is_success() {
        return Err(FetchError::Status(response.status()));
    }
    // Content-Length is not trusted, so the cap is checked on what actually arrives.
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        body.extend_from_slice(&chunk);
        if body.len() as u64 > max_bytes {
            return Err(FetchError::TooLarge(max_bytes));
        }
    }
    verify(&body, expected)?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn digest_of(bytes: &[u8]) -> Digest {
        Digest(Sha256::digest(bytes).into())
    }

    /// Answers one request with `response`, raw, then closes the connection.
    async fn serve(response: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                request.extend_from_slice(&buf[..n]);
            }
            socket.write_all(&response).await.unwrap();
            socket.shutdown().await.unwrap();
        });
        format!("http://{addr}/artifact.tar.gz")
    }

    /// No Content-Length: the client only learns the size by reading until close.
    fn ok_response(body: &[u8]) -> Vec<u8> {
        [b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n", body].concat()
    }

    #[test]
    fn parses_digest_and_displays_it_back() {
        let s = format!("sha256:{}", "0123456789abcdef".repeat(4));
        assert_eq!(s.parse::<Digest>().unwrap().to_string(), s);
    }

    #[test]
    fn rejects_malformed_digests() {
        let hex = "ab".repeat(32);
        for s in [
            hex.clone(),
            format!("sha512:{hex}"),
            format!("sha256:{}", &hex[2..]),
            format!("sha256:{hex}00"),
            format!("sha256:{}", hex.to_uppercase()),
            format!("sha256:+f{}", &hex[2..]),
            format!("sha256:zz{}", &hex[2..]),
        ] {
            assert!(
                matches!(s.parse::<Digest>(), Err(FetchError::BadDigest(_))),
                "{s}"
            );
        }
    }

    #[test]
    fn verify_accepts_matching_and_rejects_other_bytes() {
        let expected = digest_of(b"artifact");
        verify(b"artifact", &expected).unwrap();
        let err = verify(b"tampered", &expected).unwrap_err();
        assert!(matches!(err, FetchError::Mismatch { .. }), "{err}");
    }

    #[tokio::test]
    async fn fetch_returns_verified_body() {
        let url = serve(ok_response(b"artifact")).await;
        let body = fetch(&Client::new(), &url, &digest_of(b"artifact"), 1024)
            .await
            .unwrap();
        assert_eq!(body, b"artifact");
    }

    #[tokio::test]
    async fn fetch_rejects_digest_mismatch() {
        let url = serve(ok_response(b"tampered")).await;
        let err = fetch(&Client::new(), &url, &digest_of(b"artifact"), 1024)
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::Mismatch { .. }), "{err}");
    }

    #[tokio::test]
    async fn fetch_stops_past_the_size_cap() {
        let body = vec![b'x'; 4096];
        let url = serve(ok_response(&body)).await;
        let err = fetch(&Client::new(), &url, &digest_of(&body), 1024)
            .await
            .unwrap_err();
        assert!(matches!(err, FetchError::TooLarge(1024)), "{err}");
    }

    #[tokio::test]
    async fn fetch_rejects_redirects() {
        let url = serve(
            b"HTTP/1.1 302 Found\r\nLocation: http://example.com/\r\nContent-Length: 0\r\n\r\n"
                .to_vec(),
        )
        .await;
        let err = fetch(&client().unwrap(), &url, &digest_of(b""), 1024)
            .await
            .unwrap_err();
        assert!(
            matches!(err, FetchError::Status(StatusCode::FOUND)),
            "{err}"
        );
    }
}
