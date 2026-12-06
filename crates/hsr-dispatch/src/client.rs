//! Public pre-login HTTP client for `query_dispatch` and `query_gateway` endpoints.
//!
//! Uses `reqwest::blocking::Client` with `rustls-tls` (OS-independent TLS stack) and
//! automatic endpoint failover (`os01 -> os02`, `dp01 -> dp02 -> alternate regions`).

use crate::config::{BinaryVersion, ClientConfig};
use crate::error::DispatchError;
use crate::protobuf::{DispatchResponse, GatewayResponse, RegionInfo};
use reqwest::blocking::{Client, Response};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Standard client `User-Agent` header sent to dispatch, gateway, and CDN endpoints.
pub const UNITY_USER_AGENT: &str = "UnityPlayer/2019.4.34f1";

/// Default preferred global region name.
pub const DEFAULT_REGION: &str = "prod_official_asia";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const CDN_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// Reusable blocking HTTP client for pre-login dispatch RPCs and CDN downloads.
#[derive(Debug, Clone)]
pub struct DispatchClient {
    http: Client,
}

impl DispatchClient {
    /// Creates a new `DispatchClient` configured with `UnityPlayer` `User-Agent` and
    /// sensible connect/request timeouts.
    pub fn new() -> Result<Self, DispatchError> {
        let http = Client::builder()
            .user_agent(UNITY_USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(CDN_DOWNLOAD_TIMEOUT)
            .build()
            .map_err(DispatchError::ClientBuild)?;
        Ok(Self { http })
    }

    /// Queries `/query_dispatch` with automatic failover across
    /// [`ClientConfig::global_dispatch_url_list`].
    pub fn query_dispatch(
        &self,
        client_config: &ClientConfig,
        binary_version: &BinaryVersion,
    ) -> Result<DispatchResponse, DispatchError> {
        let version = binary_version.dispatch_version(client_config);
        self.query_dispatch_urls(&client_config.global_dispatch_url_list, &version)
    }

    /// Queries an explicit ordered list of `/query_dispatch` endpoints with failover.
    pub fn query_dispatch_urls(
        &self,
        dispatch_urls: &[String],
        version: &str,
    ) -> Result<DispatchResponse, DispatchError> {
        if dispatch_urls.is_empty() {
            return Err(DispatchError::AllEndpointsFailed {
                stage: "query_dispatch",
                errors: vec!["GlobalDispatchUrlList is empty".to_owned()],
            });
        }

        let query = [
            ("version", version),
            ("is_new_format", "1"),
            ("language_type", "3"),
            ("platform_type", "3"),
            ("channel_id", "1"),
            ("sub_channel_id", "1"),
        ];

        let mut errors = Vec::new();
        for base_url in dispatch_urls {
            match self.fetch_dispatch_once(base_url, &query) {
                Ok(resp) => {
                    tracing::debug!(
                        url = %base_url,
                        regions = resp.regions.len(),
                        "query_dispatch succeeded"
                    );
                    return Ok(resp);
                }
                Err(err) => {
                    tracing::warn!(url = %base_url, error = %err, "query_dispatch endpoint failed; failing over");
                    errors.push(err.to_string());
                }
            }
        }

        Err(DispatchError::AllEndpointsFailed {
            stage: "query_dispatch",
            errors,
        })
    }

    /// Queries `/query_gateway` with primary (`field 3`) -> backup (`field 7`) -> alternate
    /// region failover.
    pub fn query_gateway(
        &self,
        dispatch: &DispatchResponse,
        binary_version: &BinaryVersion,
        preferred_region: &str,
    ) -> Result<GatewayResponse, DispatchError> {
        let version = binary_version.dispatch_version_best_effort();
        self.query_gateway_with_version(
            dispatch,
            &version,
            &binary_version.dispatch_seed,
            preferred_region,
        )
    }

    /// Queries `/query_gateway` using an explicitly derived `version` and `dispatch_seed`.
    pub fn query_gateway_with_version(
        &self,
        dispatch: &DispatchResponse,
        version: &str,
        dispatch_seed: &str,
        preferred_region: &str,
    ) -> Result<GatewayResponse, DispatchError> {
        let ordered_regions = order_regions(&dispatch.regions, preferred_region);
        if ordered_regions.is_empty() {
            return Err(DispatchError::AllEndpointsFailed {
                stage: "query_gateway",
                errors: vec!["dispatch response contained no regions".to_owned()],
            });
        }

        let unix_sec = current_unix_seconds().to_string();
        let query = [
            ("version", version),
            ("dispatch_seed", dispatch_seed),
            ("platform_type", "3"),
            ("language_type", "3"),
            ("is_need_url", "1"),
            ("channel_id", "1"),
            ("sub_channel_id", "1"),
            ("account_type", "1"),
            ("t", unix_sec.as_str()),
        ];

        let mut errors = Vec::new();
        for region in ordered_regions {
            for url in region.gateway_urls() {
                match self.fetch_gateway_once(url, &region.name, &query) {
                    Ok(resp) => {
                        tracing::debug!(
                            region = %region.name,
                            url = %url,
                            ex_resource_url = %resp.ex_resource_url,
                            "query_gateway succeeded"
                        );
                        return Ok(resp);
                    }
                    Err(err) => {
                        tracing::warn!(
                            region = %region.name,
                            url = %url,
                            error = %err,
                            "query_gateway endpoint failed; failing over"
                        );
                        errors.push(err.to_string());
                    }
                }
            }
        }

        Err(DispatchError::AllEndpointsFailed {
            stage: "query_gateway",
            errors,
        })
    }

    /// Performs an HTTP GET and returns the full response body bytes (for small manifests).
    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>, DispatchError> {
        let resp = self.get_stream(url)?;
        let bytes = resp.bytes().map_err(|source| DispatchError::Http {
            url: url.to_owned(),
            source,
        })?;
        Ok(bytes.to_vec())
    }

    /// Performs an HTTP GET and returns a streaming `reqwest::blocking::Response` after checking
    /// for a 2xx status code.
    pub(crate) fn get_stream(&self, url: &str) -> Result<Response, DispatchError> {
        let resp = self
            .http
            .get(url)
            .send()
            .map_err(|source| DispatchError::Http {
                url: url.to_owned(),
                source,
            })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(DispatchError::HttpStatus {
                url: url.to_owned(),
                status: status.as_u16(),
            });
        }
        Ok(resp)
    }

    fn fetch_dispatch_once(
        &self,
        base_url: &str,
        query: &[(&str, &str)],
    ) -> Result<DispatchResponse, DispatchError> {
        let resp = self
            .http
            .get(base_url)
            .query(query)
            .timeout(RPC_TIMEOUT)
            .send()
            .map_err(|source| DispatchError::Http {
                url: base_url.to_owned(),
                source,
            })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(DispatchError::HttpStatus {
                url: base_url.to_owned(),
                status: status.as_u16(),
            });
        }
        let body = resp.text().map_err(|source| DispatchError::Http {
            url: base_url.to_owned(),
            source,
        })?;
        let decoded = DispatchResponse::decode_base64(&body)?;
        if decoded.retcode != 0 {
            return Err(DispatchError::DispatchRetcode {
                url: base_url.to_owned(),
                retcode: decoded.retcode,
                msg: decoded.msg,
            });
        }
        if decoded.regions.is_empty() {
            return Err(DispatchError::EmptyRegionList {
                url: base_url.to_owned(),
            });
        }
        Ok(decoded)
    }

    fn fetch_gateway_once(
        &self,
        base_url: &str,
        region_name: &str,
        query: &[(&str, &str)],
    ) -> Result<GatewayResponse, DispatchError> {
        let resp = self
            .http
            .get(base_url)
            .query(query)
            .timeout(RPC_TIMEOUT)
            .send()
            .map_err(|source| DispatchError::Http {
                url: base_url.to_owned(),
                source,
            })?;
        let status = resp.status();
        if !status.is_success() {
            return Err(DispatchError::HttpStatus {
                url: base_url.to_owned(),
                status: status.as_u16(),
            });
        }
        let body = resp.text().map_err(|source| DispatchError::Http {
            url: base_url.to_owned(),
            source,
        })?;
        let decoded = GatewayResponse::decode_base64(&body)?;
        if decoded.retcode != 0 {
            return Err(DispatchError::GatewayRetcode {
                url: base_url.to_owned(),
                retcode: decoded.retcode,
                msg: decoded.msg,
            });
        }
        if decoded.ex_resource_url.is_empty() {
            return Err(DispatchError::MissingExResourceUrl {
                region: region_name.to_owned(),
            });
        }
        Ok(decoded)
    }
}

/// Queries `/query_dispatch` with automatic failover across `client_config.global_dispatch_url_list`.
pub fn query_dispatch(
    client_config: &ClientConfig,
    binary_version: &BinaryVersion,
) -> Result<DispatchResponse, DispatchError> {
    let client = DispatchClient::new()?;
    client.query_dispatch(client_config, binary_version)
}

/// Queries `/query_gateway` with primary (`field 3`) -> backup (`field 7`) -> alternate region failover.
pub fn query_gateway(
    dispatch: &DispatchResponse,
    binary_version: &BinaryVersion,
    preferred_region: &str,
) -> Result<GatewayResponse, DispatchError> {
    let client = DispatchClient::new()?;
    client.query_gateway(dispatch, binary_version, preferred_region)
}

/// Orders regions so `preferred_region` (if present) is attempted first, followed by all remaining
/// regions in server-returned order as failover candidates.
#[must_use]
pub(crate) fn order_regions<'a>(
    regions: &'a [RegionInfo],
    preferred_region: &str,
) -> Vec<&'a RegionInfo> {
    let mut ordered = Vec::with_capacity(regions.len());
    if let Some(pref) = regions.iter().find(|r| r.name == preferred_region) {
        ordered.push(pref);
    }
    for region in regions {
        if region.name != preferred_region {
            ordered.push(region);
        }
    }
    ordered
}

fn current_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
