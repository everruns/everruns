//! HTTP client for internal shard routes. The link token never rides the
//! control-plane client or a tenant-selected URL.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::node_control::LinkToken;

/// A pooled client whose requests to shard members carry the fleet token.
#[derive(Clone)]
pub(crate) struct ShardHttp {
    client: reqwest::Client,
    token: Arc<Mutex<LinkToken>>,
}

impl ShardHttp {
    pub(crate) fn new(client: reqwest::Client, token: LinkToken) -> Self {
        Self {
            client,
            token: Arc::new(Mutex::new(token)),
        }
    }

    pub(crate) fn token(&self) -> LinkToken {
        self.token.lock().clone()
    }

    pub(crate) fn set_token(&self, token: LinkToken) {
        *self.token.lock() = token;
    }

    fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match self.token() {
            Some(token) => request.bearer_auth(token.as_ref()),
            None => request,
        }
    }

    pub(crate) fn get(&self, url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
        self.authorize(self.client.get(url))
    }

    pub(crate) fn post(&self, url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
        self.authorize(self.client.post(url))
    }

    pub(crate) fn delete(&self, url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
        self.authorize(self.client.delete(url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::AUTHORIZATION;

    #[test]
    fn only_configured_tokens_are_sent_and_rotation_takes_effect() {
        let http = ShardHttp::new(reqwest::Client::new(), None);
        let url = "http://127.0.0.1/shard/stats";
        assert!(
            http.get(url)
                .build()
                .unwrap()
                .headers()
                .get(AUTHORIZATION)
                .is_none()
        );

        http.set_token(Some(Arc::from("fleet-secret")));
        let request = http.get(url).build().unwrap();
        assert_eq!(request.headers()[AUTHORIZATION], "Bearer fleet-secret");

        http.set_token(None);
        assert!(
            http.post(url)
                .build()
                .unwrap()
                .headers()
                .get(AUTHORIZATION)
                .is_none()
        );
    }
}
