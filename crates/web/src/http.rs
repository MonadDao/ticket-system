//! Bounded request decoding and response policy shared by the HTTP entry points.

use std::io::ErrorKind;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ticket_application::Error;
use trillium::{Conn, Handler, Headers, Status};
use trillium_router::RouterConnExt;

/// Maximum body size for organization forms and management JSON.
pub const WORKSPACE_BODY_LIMIT: u64 = 8192;

/// An HTTP rejection or sanitized application failure.
pub enum Failure {
    /// A business or authorization error with a stable public message.
    Application(Error),
    /// An HTTP rejection before the application operation.
    Request(Status),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Application(error)
    }
}

impl From<Status> for Failure {
    fn from(status: Status) -> Self {
        Self::Request(status)
    }
}

/// HTTP response data produced by a workspace or integration handler.
pub struct Response {
    status: Status,
    content: Content,
}

enum Content {
    Empty,
    Text {
        content_type: &'static str,
        body: String,
    },
    Redirect(String),
}

impl Response {
    /// An empty response with the given status.
    pub fn empty(status: Status) -> Self {
        Self {
            status,
            content: Content::Empty,
        }
    }

    /// An HTML document rendered by Leptos.
    pub fn html(html: String) -> Self {
        Self::html_with_status(Status::Ok, html)
    }

    /// An HTML document rendered with an explicit HTTP status.
    pub fn html_with_status(status: Status, html: String) -> Self {
        Self::body(status, "text/html; charset=utf-8", html)
    }

    pub(crate) fn json(status: Status, json: Value) -> Self {
        Self::body(status, "application/json", json.to_string())
    }

    fn body(status: Status, content_type: &'static str, body: String) -> Self {
        Self {
            status,
            content: Content::Text { content_type, body },
        }
    }

    /// Redirects to a trusted URL using `303 See Other`.
    pub fn redirect(location: String) -> Self {
        Self {
            status: Status::SeeOther,
            content: Content::Redirect(location),
        }
    }

    /// Writes the response or sanitized failure and halts routing.
    pub fn send(conn: Conn, result: Result<Self, Failure>) -> Conn {
        let response = result.unwrap_or_else(|failure| match failure {
            Failure::Request(status) => Self::empty(status),
            Failure::Application(error) => {
                let status = match error {
                    Error::Unauthorized => Status::Unauthorized,
                    Error::Forbidden => Status::Forbidden,
                    Error::NotFound => Status::NotFound,
                    Error::Invalid => Status::UnprocessableEntity,
                    Error::Conflict => Status::Conflict,
                    Error::Unavailable => Status::ServiceUnavailable,
                };
                Self::json(status, json!({ "error": error.to_string() }))
            }
        });
        let conn = conn.with_status(response.status);
        match response.content {
            Content::Empty => conn.halt(),
            Content::Text { content_type, body } => conn
                .with_response_header("content-type", content_type)
                .with_body(body)
                .halt(),
            Content::Redirect(location) => conn.with_response_header("location", location).halt(),
        }
    }
}

/// Retrieves trusted state installed by the server at request dispatch.
///
/// # Errors
/// Returns an unavailable failure when the server did not install the state.
pub fn state<T: Send + Sync + 'static>(conn: &Conn) -> Result<&T, Failure> {
    conn.state().ok_or_else(|| Error::Unavailable.into())
}

/// Returns the header only if it has exactly one UTF-8 value.
pub fn single<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    let mut values = headers.get_values(name)?.iter();
    let first = values.next()?.as_str()?;
    values.next().is_none().then_some(first)
}

/// Parses a numeric route parameter.
///
/// # Errors
/// Rejects missing or malformed parameters with a bad request.
pub fn number(conn: &Conn, name: &str) -> Result<u64, Failure> {
    conn.param(name)
        .and_then(|value| {
            percent_encoding::percent_decode_str(value)
                .decode_utf8()
                .ok()
        })
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| Status::BadRequest.into())
}

/// Decodes URL query fields.
///
/// # Errors
/// Returns a bad request when the query does not match the target type.
pub fn query<T: DeserializeOwned>(conn: &Conn) -> Result<T, Status> {
    serde_urlencoded::from_str(conn.querystring()).map_err(|_| Status::BadRequest)
}

/// Reads the original request bytes up to the specified limit.
///
/// # Errors
/// Returns `413` for oversized bodies and `400` for other read errors.
pub async fn bytes(conn: &mut Conn, limit: u64) -> Result<Vec<u8>, Status> {
    use trillium::Error::{Io, ReceivedBodyTooLong};

    let status = match conn.request_body().with_max_len(limit).read_bytes().await {
        Ok(bytes) => return Ok(bytes),
        Err(ReceivedBodyTooLong(_)) => Status::PayloadTooLarge,
        // Trillium's chunked HTTP/1 decoder signals a limit breach as Unsupported.
        Err(Io(error)) if error.kind() == ErrorKind::Unsupported => Status::PayloadTooLarge,
        Err(_) => Status::BadRequest,
    };
    // Do not reuse an HTTP/1 connection with an unread or invalid body.
    conn.response_headers_mut().insert("connection", "close");
    Err(status)
}

fn content_type(conn: &Conn) -> Result<mime::Mime, Status> {
    single(conn.request_headers(), "content-type")
        .and_then(|value| value.parse().ok())
        .ok_or(Status::UnsupportedMediaType)
}

/// Decodes a browser form up to the caller's byte limit.
///
/// # Errors
/// Rejects unsupported media types, unreadable, oversized or invalid form bodies.
pub async fn form<T: DeserializeOwned>(conn: &mut Conn, limit: u64) -> Result<T, Status> {
    if content_type(conn)?.essence_str() != mime::APPLICATION_WWW_FORM_URLENCODED.as_ref() {
        return Err(Status::UnsupportedMediaType);
    }
    let body = bytes(conn, limit).await?;
    serde_urlencoded::from_bytes(&body).map_err(|_| Status::UnprocessableEntity)
}

pub(crate) async fn json_body<T: DeserializeOwned>(conn: &mut Conn) -> Result<T, Error> {
    let mime = content_type(conn).map_err(|_| Error::Invalid)?;
    if mime.type_() != mime::APPLICATION
        || (mime.subtype() != mime::JSON && mime.suffix() != Some(mime::JSON))
    {
        return Err(Error::Invalid);
    }
    let body = bytes(conn, WORKSPACE_BODY_LIMIT)
        .await
        .map_err(|_| Error::Invalid)?;
    serde_json::from_slice(&body).map_err(|_| Error::Invalid)
}

/// Preserves exact route paths and sets security headers on every HTTP response.
pub(crate) struct Protect;

impl Handler for Protect {
    async fn run(&self, conn: Conn) -> Conn {
        let path = conn.path();
        // The router otherwise trims leading and trailing slashes before matching.
        if path.starts_with("//") || (path != "/" && path.ends_with('/')) {
            return conn.with_status(Status::NotFound).halt();
        }
        conn
    }

    async fn before_send(&self, conn: Conn) -> Conn {
        let cache = if conn.path() == crate::page::CSS_PATH.as_str()
            && conn.status() == Some(Status::Ok)
            && matches!(
                conn.method(),
                trillium::Method::Get | trillium::Method::Head
            ) {
            "public, max-age=31536000, immutable"
        } else {
            "private, no-store"
        };
        conn.with_response_header("cache-control", cache)
            .with_response_header("referrer-policy", "no-referrer")
            .with_response_header("x-content-type-options", "nosniff")
            .with_response_header(
                "content-security-policy",
                "default-src 'none'; style-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trillium::Body;
    use trillium_testing::TestServer;

    #[tokio::test]
    async fn raw_body_reads_preserve_bytes_and_limit_chunked_requests()
    -> Result<(), std::num::TryFromIntError> {
        let original = b"{ \"action\": \"removed\" }\n";
        let limit = u64::try_from(original.len())?;
        let server = TestServer::new(move |mut conn: Conn| async move {
            match bytes(&mut conn, limit).await {
                Ok(body) => conn.ok(body),
                Err(status) => conn.with_status(status).halt(),
            }
        })
        .await;

        for size in [Some(limit), None] {
            let response = server
                .post("/")
                .with_body(Body::new_streaming(&original[..], size))
                .await;
            response.assert_ok();
            assert_eq!(response.body_bytes(), original);
        }
        let oversized = b"{ \"action\": \"removed\" }\n ";
        for size in [Some(limit + 1), None] {
            server
                .post("/")
                .with_body(Body::new_streaming(&oversized[..], size))
                .await
                .assert_status(413)
                .assert_header("connection", "close");
        }
        Ok(())
    }
}
