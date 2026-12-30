//! Minimal synchronous HTTP client used by source fetchers (ureq + rustls).
//! Returns status, headers (lowercased names), and body bytes.

use crate::diagnostics::{Diagnostic, Result};

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

fn err(message: String) -> Diagnostic {
    Diagnostic::new("SKILLS_HTTP_ERROR", message)
}

fn convert(
    resp: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<HttpResponse> {
    match resp {
        Ok(r) => {
            let status = r.status().as_u16();
            let headers: Vec<(String, String)> = r
                .headers()
                .iter()
                .map(|(k, v)| {
                    (
                        k.as_str().to_lowercase(),
                        v.to_str().unwrap_or("").to_string(),
                    )
                })
                .collect();
            let body = r
                .into_body()
                .read_to_vec()
                .map_err(|e| err(e.to_string()))?;
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        }
        Err(ureq::Error::StatusCode(code)) => Ok(HttpResponse {
            status: code,
            headers: vec![],
            body: vec![],
        }),
        Err(e) => Err(err(e.to_string())),
    }
}

pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpResponse> {
    match method {
        "GET" => {
            let mut req = ureq::get(url);
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            convert(req.call())
        }
        "POST" => {
            let mut req = ureq::post(url);
            for (k, v) in headers {
                req = req.header(*k, *v);
            }
            convert(req.send(body.unwrap_or(&[])))
        }
        _ => Err(err(format!("unsupported http method: {method}"))),
    }
}

pub fn get(url: &str) -> Result<HttpResponse> {
    request("GET", url, &[], None)
}

/// GET with a deadline for the whole exchange, including the body.
pub fn get_with_timeout(url: &str, timeout: std::time::Duration) -> Result<HttpResponse> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .build(),
    );
    convert(agent.get(url).call())
}

pub fn get_with_headers(url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
    request("GET", url, headers, None)
}
