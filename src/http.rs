//! The call to Jev. The transport is a trait so tests can swap it.

use crate::questions::{err, ReviewError, JEV_URL};
use serde_json::Value;
use std::time::Duration;

pub struct HttpResponse {
    pub status: u16,
    pub retry_after: Option<String>,
    pub body: String,
}

pub trait Http {
    /// POST a JSON body with a bearer key and any extra headers. Err is a transport failure (no response at all).
    fn post(&self, url: &str, api_key: &str, body: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, String>;

    /// GET a file, for --images. Err covers a failed request and any non-2xx status.
    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        Err(format!("cannot download {url}"))
    }
}

pub struct UreqHttp {
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn new() -> UreqHttp {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build();
        UreqHttp { agent: config.into() }
    }
}

impl Http for UreqHttp {
    fn post(&self, url: &str, api_key: &str, body: &str, headers: &[(&str, &str)]) -> Result<HttpResponse, String> {
        let mut req = self
            .agent
            .post(url)
            .header("Authorization", &format!("Bearer {api_key}"))
            .header("Content-Type", "application/json");
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let mut res = req.send(body).map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        let retry_after = res.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(String::from);
        let body = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
        Ok(HttpResponse { status, retry_after, body })
    }

    fn get(&self, url: &str) -> Result<Vec<u8>, String> {
        let mut res = self.agent.get(url).call().map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        res.body_mut().with_config().limit(crate::images::MAX_BYTES as u64 + 1).read_to_vec().map_err(|e| e.to_string())
    }
}

/// Seconds to wait before the retry: retry-after if it parses, else 0.5, never more than 2.
pub fn retry_wait(retry_after: Option<&str>) -> f64 {
    let wait = retry_after.map(str::trim).filter(|s| !s.is_empty()).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.5);
    wait.clamp(0.0, 2.0)
}

/// POST to Jev, one retry on 429/529. Returns the parsed JSON response.
pub fn post_jev(http: &dyn Http, api_key: &str, payload: &Value, headers: &[(&str, &str)]) -> Result<Value, ReviewError> {
    let body = payload.to_string();
    for attempt in 0..2 {
        let res = http.post(JEV_URL, api_key, &body, headers).map_err(|e| ReviewError(format!("Jev request failed: {e}")))?;
        if (200..300).contains(&res.status) {
            return serde_json::from_str(&res.body).map_err(|e| ReviewError(format!("Jev request failed: {e}")));
        }
        if (res.status == 429 || res.status == 529) && attempt == 0 {
            std::thread::sleep(Duration::from_secs_f64(retry_wait(res.retry_after.as_deref())));
            continue;
        }
        let snippet: String = res.body.chars().take(300).collect();
        return err(format!("Jev returned {}: {snippet}", res.status));
    }
    unreachable!("the loop returns on the second attempt")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    struct Fake {
        replies: RefCell<Vec<HttpResponse>>,
        calls: RefCell<usize>,
    }

    impl Http for Fake {
        fn post(&self, _: &str, _: &str, _: &str, _: &[(&str, &str)]) -> Result<HttpResponse, String> {
            *self.calls.borrow_mut() += 1;
            Ok(self.replies.borrow_mut().remove(0))
        }
    }

    fn reply(status: u16, retry: Option<&str>, body: &str) -> HttpResponse {
        HttpResponse { status, retry_after: retry.map(String::from), body: body.into() }
    }

    #[test]
    fn retries_once_on_429_then_succeeds() {
        let fake = Fake { replies: RefCell::new(vec![reply(429, Some("0"), ""), reply(200, None, "{\"ok\":1}")]), calls: RefCell::new(0) };
        let v = post_jev(&fake, "k", &json!({}), &[]).unwrap();
        assert_eq!(v["ok"], 1);
        assert_eq!(*fake.calls.borrow(), 2);
    }

    #[test]
    fn second_429_is_an_error_and_other_codes_do_not_retry() {
        let fake = Fake { replies: RefCell::new(vec![reply(529, Some("0"), ""), reply(529, Some("0"), "busy")]), calls: RefCell::new(0) };
        let e = post_jev(&fake, "k", &json!({}), &[]).unwrap_err();
        assert_eq!(e.0, "Jev returned 529: busy");
        let fake = Fake { replies: RefCell::new(vec![reply(401, None, "no key")]), calls: RefCell::new(0) };
        assert_eq!(post_jev(&fake, "k", &json!({}), &[]).unwrap_err().0, "Jev returned 401: no key");
        assert_eq!(*fake.calls.borrow(), 1);
    }

    #[test]
    fn wait_is_capped_at_two_seconds() {
        assert_eq!(retry_wait(Some("30")), 2.0);
        assert_eq!(retry_wait(Some("1.5")), 1.5);
        assert_eq!(retry_wait(Some("soon")), 0.5);
        assert_eq!(retry_wait(None), 0.5);
    }
}
