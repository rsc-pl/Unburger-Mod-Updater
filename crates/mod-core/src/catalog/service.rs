use std::time::Duration;

use reqwest::header::{CACHE_CONTROL, ETAG, IF_NONE_MATCH};
use reqwest::StatusCode;

use crate::catalog::schema::{validate_catalog, CatalogIndex};
use crate::error::{CoreError, Result};
use crate::state::StateStore;

#[derive(Debug, Clone)]
pub struct CatalogFetchResult {
    pub index: CatalogIndex,
    pub from_cache: bool,
    pub offline: bool,
    pub etag: Option<String>,
}

pub struct CatalogService {
    client: reqwest::Client,
}

impl CatalogService {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!(
                "UnburgerModUpdater/",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { client })
    }

    pub async fn fetch_or_cached(
        &self,
        catalog_url: &str,
        store: &StateStore,
    ) -> Result<CatalogFetchResult> {
        let cached = store.load_catalog_cache()?;
        let cached_for_url = cached.filter(|c| c.catalog_url == catalog_url);

        let mut req = self
            .client
            .get(catalog_url)
            .header(CACHE_CONTROL, "no-cache");
        if let Some(ref entry) = cached_for_url
            && let Some(ref etag) = entry.etag
        {
            req = req.header(IF_NONE_MATCH, etag);
        }

        match req.send().await {
            Ok(resp) if resp.status() == StatusCode::NOT_MODIFIED => {
                if let Some(entry) = cached_for_url {
                    let index: CatalogIndex = serde_json::from_str(&entry.raw_json)?;
                    validate_catalog(&index)?;
                    return Ok(CatalogFetchResult {
                        index,
                        from_cache: true,
                        offline: false,
                        etag: entry.etag,
                    });
                }
                Err(CoreError::InvalidCatalog(
                    "received 304 Not Modified with empty local cache".to_string(),
                ))
            }
            Ok(resp) if resp.status().is_success() => {
                let etag = resp
                    .headers()
                    .get(ETAG)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let body = resp.text().await?;
                let index: CatalogIndex = serde_json::from_str(&body)?;
                validate_catalog(&index)?;
                store.save_catalog_cache(catalog_url, etag.as_deref(), &body)?;
                Ok(CatalogFetchResult {
                    index,
                    from_cache: false,
                    offline: false,
                    etag,
                })
            }
            Ok(resp) => {
                let status = resp.status().as_u16();
                if let Some(entry) = cached_for_url {
                    let index: CatalogIndex = serde_json::from_str(&entry.raw_json)?;
                    validate_catalog(&index)?;
                    return Ok(CatalogFetchResult {
                        index,
                        from_cache: true,
                        offline: true,
                        etag: entry.etag,
                    });
                }
                Err(CoreError::HttpStatus {
                    status,
                    url: catalog_url.to_string(),
                })
            }
            Err(err) => {
                if let Some(entry) = cached_for_url {
                    let index: CatalogIndex = serde_json::from_str(&entry.raw_json)?;
                    validate_catalog(&index)?;
                    return Ok(CatalogFetchResult {
                        index,
                        from_cache: true,
                        offline: true,
                        etag: entry.etag,
                    });
                }
                Err(CoreError::Network(err))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn valid_catalog_json() -> String {
        r#"{
            "schema_version": 1,
            "generated_at": "2026-12-28T12:00:00Z",
            "games": [
                {
                    "id": "demo-switch",
                    "title": "Demo Switch",
                    "summary": { "pl": "Test", "en": "Test" },
                    "latest_release": {
                        "tag": "v1.0.0",
                        "version": "1.0.0",
                        "published_at": "2026-12-28T10:00:00Z",
                        "release_url": "https://github.com/unburger/demo/releases/tag/v1.0.0"
                    },
                    "targets": [
                        {
                            "id": "switch",
                            "target_kind": "switch_layeredfs",
                            "platform_badge": "switch",
                            "label": { "pl": "Switch", "en": "Switch" },
                            "supported_hosts": ["windows", "linux", "android"],
                            "resolved_assets": {
                                "any": {
                                    "name": "demo.zip",
                                    "url": "https://github.com/unburger/demo/releases/download/v1.0.0/demo.zip",
                                    "size_bytes": 128,
                                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                                }
                            },
                            "pipeline": [{ "step": "extract_to_staging" }]
                        }
                    ]
                }
            ]
        }"#
        .to_string()
    }

    #[tokio::test]
    async fn uses_etag_cache_and_offline_fallback() {
        let server = MockServer::start().await;
        let url = format!("{}/index.json", server.uri());
        let store = StateStore::open_in_memory().unwrap();
        let svc = CatalogService::new().unwrap();

        Mock::given(method("GET"))
            .and(path("/index.json"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("ETag", "\"v1-etag\"")
                    .set_body_string(valid_catalog_json()),
            )
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let first = svc.fetch_or_cached(&url, &store).await.unwrap();
        assert!(!first.from_cache);
        assert!(!first.offline);
        assert_eq!(first.etag.as_deref(), Some("\"v1-etag\""));

        Mock::given(method("GET"))
            .and(path("/index.json"))
            .and(header("If-None-Match", "\"v1-etag\""))
            .respond_with(ResponseTemplate::new(304))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let second = svc.fetch_or_cached(&url, &store).await.unwrap();
        assert!(second.from_cache);
        assert!(!second.offline);

        Mock::given(method("GET"))
            .and(path("/index.json"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let third = svc.fetch_or_cached(&url, &store).await.unwrap();
        assert!(third.from_cache);
        assert!(third.offline);
        assert_eq!(third.index.games.len(), 1);
    }
}
