//! A network-free stand-in for `gpui_http_client`.
//!
//! gpui 0.2.2 depends on `gpui_http_client` unconditionally so its `img()`
//! element can fetch images from URLs. That crate brings a full HTTP stack
//! (reqwest, hyper, rustls, h2) into every gpui app, even though gpui installs
//! a client that refuses every request unless the app supplies a real one.
//!
//! This crate replaces it through `[patch.crates-io]`. It keeps the API
//! surface gpui compiles against (the `HttpClient` trait, `AsyncBody`, and the
//! `http` and `url` data types) and contains no way to make a request. Images
//! from URLs fail to load; everything else in gpui is unaffected.

use std::io::{Cursor, Read as _};
use std::pin::Pin;
use std::task::{Context, Poll};

use futures::future::BoxFuture;

pub use anyhow::{Result, anyhow};
pub use http::{self, HeaderValue, Method, Request, Response, StatusCode, Uri, request::Builder};
pub use url::Url;

/// The interface gpui holds its HTTP client through. Nothing in this crate
/// implements it; gpui's built-in implementation rejects every request.
pub trait HttpClient: 'static + Send + Sync {
    fn type_name(&self) -> &'static str;

    fn user_agent(&self) -> Option<&HeaderValue>;

    fn send(&self, req: Request<AsyncBody>) -> BoxFuture<'static, Result<Response<AsyncBody>>>;

    fn get(
        &self,
        uri: &str,
        body: AsyncBody,
        _follow_redirects: bool,
    ) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
        match Builder::new().uri(uri).body(body) {
            Ok(request) => self.send(request),
            Err(error) => Box::pin(async move { Err(error.into()) }),
        }
    }

    fn proxy(&self) -> Option<&Url>;
}

/// A request or response body held in memory.
#[derive(Default)]
pub struct AsyncBody(Inner);

#[derive(Default)]
enum Inner {
    /// No body, as distinct from a body of zero length.
    #[default]
    Empty,
    Bytes(Cursor<Vec<u8>>),
}

impl AsyncBody {
    pub fn empty() -> Self {
        Self(Inner::Empty)
    }
}

impl From<()> for AsyncBody {
    fn from(_: ()) -> Self {
        Self::empty()
    }
}

impl From<Vec<u8>> for AsyncBody {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Inner::Bytes(Cursor::new(bytes)))
    }
}

impl From<String> for AsyncBody {
    fn from(text: String) -> Self {
        text.into_bytes().into()
    }
}

impl From<&'static str> for AsyncBody {
    fn from(text: &'static str) -> Self {
        text.as_bytes().to_vec().into()
    }
}

impl futures::AsyncRead for AsyncBody {
    fn poll_read(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Ready(match &mut self.get_mut().0 {
            Inner::Empty => Ok(0),
            Inner::Bytes(cursor) => cursor.read(buf),
        })
    }
}
