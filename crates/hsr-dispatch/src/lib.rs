//! Local startup config parsers (`BinaryVersion.bytes`, `ClientConfig.bytes`),
//! hand-rolled Protobuf pre-login dispatch/gateway HTTP client (`rustls-tls`),
//! and parallel MD5-verified `DesignData` CDN downloader & cache manager.
//!
//! 100% Pure Safe Rust (`#![forbid(unsafe_code)]`), OS-independent across
//! Windows, Linux, and macOS, with zero hardcoded patch versions, hashes, or URLs.

#![forbid(unsafe_code)]

pub mod client;
pub mod config;
pub mod downloader;
pub mod error;
pub mod protobuf;

pub use client::{DEFAULT_REGION, DispatchClient, UNITY_USER_AGENT, query_dispatch, query_gateway};
pub use config::{BinaryVersion, ClientConfig};
pub use downloader::{
    CachedRevisionInfo, CdnDownloader, DownloadOptions, DownloadedDesignData, GameInfo,
    SUPPORTED_LANGUAGES, build_start_textmap_sub_ids, bundle_dest_path, bundle_url,
    is_start_textmap_bundle, md5_hex_bytes, md5_hex_file, resolve_game_info,
    resolve_offline_design_data, select_required_bundles, sync_design_data,
};
pub use error::DispatchError;
pub use protobuf::{DispatchResponse, GatewayResponse, RegionInfo};

#[cfg(test)]
#[allow(clippy::too_many_lines)]
mod tests {
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use hsr_designdata::{
        ByteHash16, DESIGNV_MAGIC, DESIGNV_VERSION, DesignVIndex, SrmiManifest, designv_sub_id,
    };
    use std::collections::HashMap;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    // -------------------------------------------------------------------------
    // Encoding helpers for synthetic unit tests
    // -------------------------------------------------------------------------

    fn push_be_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u16).to_be_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn push_proto_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
    }

    fn push_proto_tag(out: &mut Vec<u8>, field_num: u32, wire_type: u8) {
        push_proto_varint(out, (u64::from(field_num) << 3) | u64::from(wire_type));
    }

    fn push_proto_str(out: &mut Vec<u8>, field_num: u32, s: &str) {
        push_proto_tag(out, field_num, 2);
        push_proto_varint(out, s.len() as u64);
        out.extend_from_slice(s.as_bytes());
    }

    fn push_proto_bytes(out: &mut Vec<u8>, field_num: u32, bytes: &[u8]) {
        push_proto_tag(out, field_num, 2);
        push_proto_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    fn push_proto_varint_field(out: &mut Vec<u8>, field_num: u32, val: u64) {
        push_proto_tag(out, field_num, 0);
        push_proto_varint(out, val);
    }

    fn build_srmi_v3(revision: u32, content_md5_hex: &str, file_size: u64) -> Vec<u8> {
        let mut raw_be = [0u8; 16];
        for (i, chunk) in content_md5_hex.as_bytes().chunks_exact(2).enumerate() {
            let s = std::str::from_utf8(chunk).unwrap_or("00");
            raw_be[i] = u8::from_str_radix(s, 16).unwrap_or(0);
        }
        // SRMI stores ByteHash16 as 4 x u32 LE.
        let mut le_words = [0u8; 16];
        for i in 0..4 {
            let word = u32::from_be_bytes([
                raw_be[i * 4],
                raw_be[i * 4 + 1],
                raw_be[i * 4 + 2],
                raw_be[i * 4 + 3],
            ]);
            le_words[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }

        let mut out = Vec::with_capacity(66);
        out.extend_from_slice(b"SRMI");
        out.extend_from_slice(&3u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&66u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&12u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&revision.to_le_bytes());
        out.extend_from_slice(&le_words);
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&1_730_000_000u64.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&revision.saturating_sub(1).to_le_bytes());
        out
    }

    struct SynthBundle<'a> {
        tag: &'a str,
        sub_paths: &'a [&'a str],
        payload: &'a [u8],
    }

    fn build_designv_bytes(bundles: &[SynthBundle<'_>]) -> Vec<u8> {
        let total_entries: u32 = bundles.iter().map(|b| b.sub_paths.len() as u32).sum();
        let mut out = Vec::new();
        out.extend_from_slice(&DESIGNV_MAGIC.to_be_bytes());
        out.extend_from_slice(&DESIGNV_VERSION.to_be_bytes());
        out.extend_from_slice(&(bundles.len() as u32).to_be_bytes());
        out.extend_from_slice(&total_entries.to_be_bytes());

        for b in bundles {
            let sub_ids: Vec<u64> = b.sub_paths.iter().map(|p| designv_sub_id(p)).collect();
            let bid = sub_ids.first().copied().unwrap_or(0);
            let md5_hex = md5_hex_bytes(b.payload);
            let mut md5_raw = [0u8; 16];
            for (i, chunk) in md5_hex.as_bytes().chunks_exact(2).enumerate() {
                let s = std::str::from_utf8(chunk).unwrap_or("00");
                md5_raw[i] = u8::from_str_radix(s, 16).unwrap_or(0);
            }
            out.extend_from_slice(&bid.to_be_bytes());
            out.extend_from_slice(&md5_raw);
            out.extend_from_slice(&(b.payload.len() as u64).to_be_bytes());
            out.extend_from_slice(&(sub_ids.len() as u32).to_be_bytes());
            let mut offset = 0u32;
            let per = if sub_ids.is_empty() {
                0
            } else {
                (b.payload.len() / sub_ids.len()) as u32
            };
            for (idx, sid) in sub_ids.iter().enumerate() {
                let sz = if idx + 1 == sub_ids.len() {
                    (b.payload.len() as u32).saturating_sub(offset)
                } else {
                    per
                };
                out.extend_from_slice(&sid.to_be_bytes());
                out.extend_from_slice(&sz.to_be_bytes());
                out.extend_from_slice(&offset.to_be_bytes());
                offset = offset.saturating_add(sz);
            }
            push_be_str(&mut out, b.tag);
            out.push(0x80);
        }
        out
    }

    fn make_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "hsr_dispatch_test_{label}_{}_{}_{seq}",
            std::process::id(),
            nanos
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Tiny single-threaded mock HTTP/1.1 server for deterministic local tests.
    fn spawn_mock_http_server(
        routes: HashMap<String, (u16, Vec<u8>)>,
        max_requests: usize,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(e) => panic!("failed to bind mock HTTP server: {e}"),
        };
        let addr = match listener.local_addr() {
            Ok(a) => a,
            Err(e) => panic!("failed to read mock HTTP addr: {e}"),
        };
        let routes = Arc::new(routes);
        let handle = thread::spawn(move || {
            for _ in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut req_buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut req_buf) else {
                    continue;
                };
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let path_no_qs = path.split('?').next().unwrap_or(path);
                let (status, body) = routes
                    .get(path_no_qs)
                    .cloned()
                    .unwrap_or_else(|| (404, b"not found".to_vec()));
                let reason = match status {
                    200 => "OK",
                    404 => "Not Found",
                    _ => "Error",
                };
                let header = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}"), handle)
    }

    // -------------------------------------------------------------------------
    // Unit Tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_binary_version_parse_and_dispatch_version_fallback() {
        let mut buf = Vec::new();
        push_be_str(&mut buf, "V4.8Live");
        buf.extend_from_slice(&18_000_001u32.to_be_bytes());
        buf.extend_from_slice(&4u32.to_be_bytes());
        buf.extend_from_slice(&8u32.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        for i in 0..15u32 {
            buf.extend_from_slice(&(100 + i).to_be_bytes());
        }
        push_be_str(&mut buf, "20261201-0100");
        push_be_str(&mut buf, "PROD");
        push_be_str(&mut buf, "");
        push_be_str(&mut buf, "StartAsset");
        push_be_str(&mut buf, "StartDesignData");
        push_be_str(&mut buf, "abcdef1234");
        push_be_str(
            &mut buf,
            "20261201-0100-V4.8Live-18000001-OSPRODWin4.8.0-OSLive",
        );
        push_be_str(&mut buf, "0123456789abcdef0123456789abcdef");
        buf.extend_from_slice(&18_000_001u32.to_be_bytes());
        buf.push(1);
        push_be_str(&mut buf, "ps-client-id");

        let parsed = BinaryVersion::parse(&buf);
        assert!(parsed.is_ok(), "BinaryVersion::parse failed: {parsed:?}");
        let Ok(bv) = parsed else {
            return;
        };
        assert_eq!(bv.branch, "V4.8Live");
        assert_eq!(bv.revision, 18_000_001);
        assert_eq!(bv.client_version_string(), "4.8.0");
        assert_eq!(bv.asset_version[0], 100);
        assert_eq!(bv.asset_version[14], 114);
        assert_eq!(bv.dispatch_seed, "abcdef1234");
        assert!(bv.is_enable_exclude_asset);
        assert_eq!(bv.sdk_ps_client_id, "ps-client-id");

        let os_cfg = ClientConfig {
            channel_name: "OverSeaLive".to_owned(),
            bundle_identifier: "com.test".to_owned(),
            product_name: "Star Rail".to_owned(),
            script_defines: "OVERSEA_BUILD".to_owned(),
            global_dispatch_url_list: vec![],
            origin_test_global_dispatch_url_list: vec![],
            origin_cb_global_dispatch_url_list: vec![],
            origin_live_global_dispatch_url_list: vec![],
            default_server_index: 0,
        };
        assert_eq!(bv.dispatch_version(&os_cfg), "OSPRODWin4.8.0");

        // Fallback when BuildId lacks a 5th component
        let mut bv_fallback = bv.clone();
        bv_fallback.build_id = "short-build-id".to_owned();
        assert_eq!(bv_fallback.dispatch_version(&os_cfg), "OSPRODWin4.8.0");

        let mut cn_cfg = os_cfg;
        cn_cfg.script_defines = "CN_BUILD".to_owned();
        assert_eq!(bv_fallback.dispatch_version(&cn_cfg), "CNPRODWin4.8.0");

        // Trailing bytes rejected
        buf.push(0xFF);
        assert!(matches!(
            BinaryVersion::parse(&buf),
            Err(DispatchError::TrailingBytes { .. })
        ));
    }

    #[test]
    fn test_client_config_parse_and_corrupt_rejection() {
        let mut buf = Vec::new();
        push_be_str(&mut buf, "OverSeaLive");
        push_be_str(&mut buf, "com.HoYoverse.hkrpgoversea");
        push_be_str(&mut buf, "Star Rail");
        push_be_str(&mut buf, "OVERSEA_BUILD");
        buf.extend_from_slice(&2u32.to_be_bytes());
        push_be_str(&mut buf, "https://example.invalid/os01/query_dispatch");
        push_be_str(&mut buf, "https://example.invalid/os02/query_dispatch");
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&0u32.to_be_bytes());
        buf.extend_from_slice(&1u32.to_be_bytes());
        push_be_str(&mut buf, "https://example.invalid/live/query_dispatch");
        buf.extend_from_slice(&(-1i32).to_be_bytes());

        let parsed = ClientConfig::parse(&buf);
        assert!(parsed.is_ok(), "ClientConfig::parse failed: {parsed:?}");
        if let Ok(cc) = parsed {
            assert_eq!(cc.channel_name, "OverSeaLive");
            assert_eq!(cc.global_dispatch_url_list.len(), 2);
            assert_eq!(cc.origin_live_global_dispatch_url_list.len(), 1);
            assert_eq!(cc.default_server_index, -1);
        }

        // Trailing byte check
        buf.push(0x00);
        assert!(matches!(
            ClientConfig::parse(&buf),
            Err(DispatchError::TrailingBytes { .. })
        ));
    }

    #[test]
    fn test_protobuf_dispatch_and_gateway_decoding() {
        let mut region_bytes = Vec::new();
        push_proto_str(&mut region_bytes, 1, "prod_official_asia");
        push_proto_str(&mut region_bytes, 3, "https://dp01.invalid/query_gateway");
        push_proto_str(&mut region_bytes, 4, "2");
        push_proto_str(&mut region_bytes, 5, "Asia");
        push_proto_str(&mut region_bytes, 7, "https://dp02.invalid/query_gateway");
        // Unknown fixed32/fixed64/varint fields must be skipped cleanly
        push_proto_tag(&mut region_bytes, 99, 5);
        region_bytes.extend_from_slice(&0x1234_5678u32.to_le_bytes());

        let mut dispatch_raw = Vec::new();
        push_proto_varint_field(&mut dispatch_raw, 1, 0);
        push_proto_str(&mut dispatch_raw, 2, "OK");
        push_proto_bytes(&mut dispatch_raw, 4, &region_bytes);
        push_proto_tag(&mut dispatch_raw, 50, 1);
        dispatch_raw.extend_from_slice(&0xDEAD_BEEF_CAFE_BABEu64.to_le_bytes());

        let b64 = format!("  {}\r\n", STANDARD.encode(&dispatch_raw));
        let decoded = DispatchResponse::decode_base64(&b64);
        assert!(
            decoded.is_ok(),
            "DispatchResponse decode failed: {decoded:?}"
        );
        if let Ok(d) = decoded {
            assert_eq!(d.retcode, 0);
            assert_eq!(d.msg, "OK");
            assert_eq!(d.regions.len(), 1);
            assert_eq!(d.regions[0].name, "prod_official_asia");
            assert_eq!(
                d.regions[0].gateway_urls(),
                vec![
                    "https://dp01.invalid/query_gateway",
                    "https://dp02.invalid/query_gateway"
                ]
            );
        }

        let mut gw_raw = Vec::new();
        push_proto_str(&mut gw_raw, 5, "https://cdn.invalid/design_data/rev");
        push_proto_str(&mut gw_raw, 6, "https://cdn.invalid/asb/rev");
        push_proto_str(&mut gw_raw, 7, "https://cdn.invalid/lua/rev");
        push_proto_varint_field(&mut gw_raw, 12, 0);
        push_proto_str(&mut gw_raw, 13, "");
        push_proto_str(&mut gw_raw, 14, "prod_official_asia");
        push_proto_varint_field(&mut gw_raw, 15, 1);
        push_proto_str(&mut gw_raw, 694, "https://cdn.invalid/ifix/rev");

        let gw_b64 = STANDARD.encode(&gw_raw);
        let gw = GatewayResponse::decode_base64(&gw_b64);
        assert!(gw.is_ok(), "GatewayResponse decode failed: {gw:?}");
        if let Ok(g) = gw {
            assert_eq!(g.retcode, 0);
            assert_eq!(g.ex_resource_url, "https://cdn.invalid/design_data/rev");
            assert_eq!(g.asset_bundle_url, "https://cdn.invalid/asb/rev");
            assert_eq!(g.lua_url, "https://cdn.invalid/lua/rev");
            assert_eq!(g.name, "prod_official_asia");
            assert!(g.enable_design_data_update);
        }

        // Invalid wire type rejected
        let bad = [0x0B]; // field 1, wire type 3 (unsupported group)
        assert!(matches!(
            DispatchResponse::decode(&bad),
            Err(DispatchError::InvalidProtobuf(_))
        ));
    }

    #[test]
    fn test_bundle_selection_url_paths_and_start_textmap_filtering() {
        let common_payload = b"common-excel-and-config-data";
        let start_en_payload = b"start-textmap-en-data";
        let full_en_payload = b"full-textmap-en-data";
        let full_jp_payload = b"full-textmap-jp-data";

        let dv_bytes = build_designv_bytes(&[
            SynthBundle {
                tag: "",
                sub_paths: &["BakedConfig/ExcelOutput/AvatarConfig.bytes"],
                payload: common_payload,
            },
            SynthBundle {
                tag: "",
                sub_paths: &[
                    "BakedConfig/ExcelOutput/TextmapMain_en.bytes",
                    "BakedConfig/ExcelOutput/TextmapMain_en.binary_header.bytes",
                ],
                payload: start_en_payload,
            },
            SynthBundle {
                tag: "en",
                sub_paths: &["BakedConfig/ExcelOutput/Textmap_en.bytes"],
                payload: full_en_payload,
            },
            SynthBundle {
                tag: "jp",
                sub_paths: &["BakedConfig/ExcelOutput/Textmap_jp.bytes"],
                payload: full_jp_payload,
            },
        ]);

        let index = DesignVIndex::parse(&dv_bytes);
        assert!(index.is_ok(), "DesignVIndex::parse failed: {index:?}");
        let Ok(index) = index else {
            return;
        };

        let start_ids = build_start_textmap_sub_ids(&index);
        assert!(!is_start_textmap_bundle(&index.bundles[0], &start_ids));
        assert!(is_start_textmap_bundle(&index.bundles[1], &start_ids));
        assert!(!is_start_textmap_bundle(&index.bundles[2], &start_ids));

        // Without StartTextMap, requesting ["en"] selects bundle 0 + bundle 2
        let sel = select_required_bundles(&index, &["en".to_owned()], false);
        assert!(sel.is_ok());
        if let Ok(s) = sel {
            let idxs: Vec<usize> = s.iter().map(|b| b.index).collect();
            assert_eq!(idxs, vec![0, 2]);
            assert_eq!(
                bundle_url("https://cdn.invalid/dd/", s[0]),
                format!(
                    "https://cdn.invalid/dd/client/Windows/{}.bytes",
                    s[0].md5_hex
                )
            );
            assert_eq!(
                bundle_url("https://cdn.invalid/dd", s[1]),
                format!(
                    "https://cdn.invalid/dd/client/Windows/en/{}.bytes",
                    s[1].md5_hex
                )
            );
            let win = Path::new("cache/Windows");
            assert_eq!(
                bundle_dest_path(win, s[0]),
                win.join(format!("{}.bytes", s[0].md5_hex))
            );
            assert_eq!(
                bundle_dest_path(win, s[1]),
                win.join("en").join(format!("{}.bytes", s[1].md5_hex))
            );
        }

        // With StartTextMap + "all", selects all 4 bundles
        let sel_all = select_required_bundles(&index, &["all".to_owned()], true);
        assert_eq!(sel_all.ok().map(|v| v.len()), Some(4));

        // Unknown language returns UnknownLanguage
        assert!(matches!(
            select_required_bundles(&index, &["xx".to_owned()], false),
            Err(DispatchError::UnknownLanguage { .. })
        ));
    }

    #[test]
    fn test_mock_http_failover_atomic_download_and_offline_resolution() {
        let common_payload = b"mock-common-bundle-content-1234567890";
        let en_payload = b"mock-english-textmap-bundle-content";
        let dv_bytes = build_designv_bytes(&[
            SynthBundle {
                tag: "",
                sub_paths: &["BakedConfig/ConfigManifest.json"],
                payload: common_payload,
            },
            SynthBundle {
                tag: "en",
                sub_paths: &["BakedConfig/ExcelOutput/Textmap_en.bytes"],
                payload: en_payload,
            },
        ]);
        let dv_md5 = md5_hex_bytes(&dv_bytes);
        let srmi_bytes = build_srmi_v3(20_000_002, &dv_md5, dv_bytes.len() as u64);

        let common_md5 = md5_hex_bytes(common_payload);
        let en_md5 = md5_hex_bytes(en_payload);

        let mut dispatch_bad_ret = Vec::new();
        push_proto_varint_field(&mut dispatch_bad_ret, 1, 3);
        push_proto_str(&mut dispatch_bad_ret, 2, "version mismatch");

        let mut routes: HashMap<String, (u16, Vec<u8>)> = HashMap::new();
        routes.insert(
            "/dispatch_fail".to_owned(),
            (200, STANDARD.encode(&dispatch_bad_ret).into_bytes()),
        );
        routes.insert("/gw_fail".to_owned(), (500, b"boom".to_vec()));
        routes.insert(
            "/client/Windows/M_DesignV.bytes".to_owned(),
            (200, srmi_bytes),
        );
        routes.insert(
            format!("/client/Windows/DesignV_{dv_md5}.bytes"),
            (200, dv_bytes.clone()),
        );
        routes.insert(
            format!("/client/Windows/{common_md5}.bytes"),
            (200, common_payload.to_vec()),
        );
        routes.insert(
            format!("/client/Windows/en/{en_md5}.bytes"),
            (200, en_payload.to_vec()),
        );

        // Bind actual server port first so URLs inside protobuf payloads match the real port!
        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(e) => panic!("bind failed: {e}"),
        };
        let base_url = match listener.local_addr() {
            Ok(a) => format!("http://{a}"),
            Err(e) => panic!("local_addr failed: {e}"),
        };

        let mut region_ok = Vec::new();
        push_proto_str(&mut region_ok, 1, "prod_official_asia");
        push_proto_str(&mut region_ok, 3, &format!("{base_url}/gw_fail"));
        push_proto_str(&mut region_ok, 7, &format!("{base_url}/gw_ok"));

        let mut dispatch_ok = Vec::new();
        push_proto_bytes(&mut dispatch_ok, 4, &region_ok);

        let mut gw_real = Vec::new();
        push_proto_str(&mut gw_real, 5, &base_url);
        push_proto_str(&mut gw_real, 14, "prod_official_asia");
        push_proto_varint_field(&mut gw_real, 15, 1);

        routes.insert(
            "/dispatch_ok".to_owned(),
            (200, STANDARD.encode(&dispatch_ok).into_bytes()),
        );
        routes.insert(
            "/gw_ok".to_owned(),
            (200, STANDARD.encode(&gw_real).into_bytes()),
        );

        // We expect:
        // Run 1: dispatch_fail + dispatch_ok + gw_fail + gw_ok + M_DesignV + DesignV + 2 bundles = 8 reqs
        // Run 2 (cached): dispatch_fail + dispatch_ok + gw_fail + gw_ok + M_DesignV = 5 reqs
        // Run 3 (corrupted bundle re-download): dispatch_fail + dispatch_ok + gw_fail + gw_ok + M_DesignV + 1 bundle = 6 reqs
        let routes_arc = Arc::new(routes);
        let server_handle = thread::spawn(move || {
            for _ in 0..19 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut req_buf = [0u8; 4096];
                let Ok(n) = stream.read(&mut req_buf) else {
                    continue;
                };
                let req_text = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let path_no_qs = path.split('?').next().unwrap_or(path);
                let (status, body) = routes_arc
                    .get(path_no_qs)
                    .cloned()
                    .unwrap_or_else(|| (404, b"not found".to_vec()));
                let header = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });

        let tmp = TempDirGuard(make_temp_dir("mock_sync"));
        let game_dir = tmp.0.join("game");
        let sa_dir = game_dir.join("StarRail_Data").join("StreamingAssets");
        let _ = fs::create_dir_all(&sa_dir);

        // Write synthetic BinaryVersion.bytes & ClientConfig.bytes pointing to our mock server
        let mut bv_raw = Vec::new();
        push_be_str(&mut bv_raw, "V4.8Live");
        bv_raw.extend_from_slice(&1u32.to_be_bytes());
        bv_raw.extend_from_slice(&4u32.to_be_bytes());
        bv_raw.extend_from_slice(&8u32.to_be_bytes());
        bv_raw.extend_from_slice(&0u32.to_be_bytes());
        for _ in 0..15 {
            bv_raw.extend_from_slice(&0u32.to_be_bytes());
        }
        push_be_str(&mut bv_raw, "20261201");
        push_be_str(&mut bv_raw, "PROD");
        push_be_str(&mut bv_raw, "");
        push_be_str(&mut bv_raw, "StartAsset");
        push_be_str(&mut bv_raw, "StartDesignData");
        push_be_str(&mut bv_raw, "1234567890");
        push_be_str(&mut bv_raw, "2026-01-V4.8-1-OSPRODWin4.8.0-OS");
        push_be_str(&mut bv_raw, "00000000000000000000000000000000");
        bv_raw.extend_from_slice(&1u32.to_be_bytes());
        bv_raw.push(1);
        push_be_str(&mut bv_raw, "");
        assert!(fs::write(sa_dir.join("BinaryVersion.bytes"), &bv_raw).is_ok());

        let mut cc_raw = Vec::new();
        push_be_str(&mut cc_raw, "OverSeaLive");
        push_be_str(&mut cc_raw, "com.test");
        push_be_str(&mut cc_raw, "Star Rail");
        push_be_str(&mut cc_raw, "OVERSEA_BUILD");
        cc_raw.extend_from_slice(&2u32.to_be_bytes());
        push_be_str(&mut cc_raw, &format!("{base_url}/dispatch_fail"));
        push_be_str(&mut cc_raw, &format!("{base_url}/dispatch_ok"));
        cc_raw.extend_from_slice(&0u32.to_be_bytes());
        cc_raw.extend_from_slice(&0u32.to_be_bytes());
        cc_raw.extend_from_slice(&0u32.to_be_bytes());
        cc_raw.extend_from_slice(&0i32.to_be_bytes());
        assert!(fs::write(sa_dir.join("ClientConfig.bytes"), &cc_raw).is_ok());

        let cache_dir = tmp.0.join("cache");
        let opts = DownloadOptions {
            cache_dir: cache_dir.clone(),
            languages: vec!["en".to_owned()],
            region: "prod_official_asia".to_owned(),
            jobs: 2,
            offline: false,
            include_start_textmaps: false,
        };

        // Run 1: Fresh download (DesignV + 2 bundles = 3 downloaded, 0 cached)
        let r1 = sync_design_data(&game_dir, &opts);
        assert!(r1.is_ok(), "Run 1 sync failed: {r1:?}");
        if let Ok(d) = r1 {
            assert_eq!(d.revision, 20_000_002);
            assert_eq!(d.designv_md5, dv_md5);
            assert_eq!(d.downloaded_files, 3);
            assert_eq!(d.cached_files, 0);
            assert_eq!(
                d.total_bytes,
                (dv_bytes.len() + common_payload.len() + en_payload.len()) as u64
            );
            assert!(d.windows_dir.join("M_DesignV.bytes").is_file());
        }

        // Run 2: Full cache hit (0 downloaded, 3 cached)
        let r2 = sync_design_data(&game_dir, &opts);
        assert!(r2.is_ok(), "Run 2 sync failed: {r2:?}");
        if let Ok(d) = r2 {
            assert_eq!(d.downloaded_files, 0);
            assert_eq!(d.cached_files, 3);
        }

        // Run 3: Corrupt one cached file (same length, wrong bytes) -> re-downloaded!
        let en_file = cache_dir
            .join("designdata")
            .join("20000002")
            .join("Windows")
            .join("en")
            .join(format!("{en_md5}.bytes"));
        let corrupt = vec![b'X'; en_payload.len()];
        assert!(fs::write(&en_file, &corrupt).is_ok());

        let r3 = sync_design_data(&game_dir, &opts);
        assert!(r3.is_ok(), "Run 3 re-download failed: {r3:?}");
        if let Ok(d) = r3 {
            assert_eq!(d.downloaded_files, 1);
            assert_eq!(d.cached_files, 2);
        }
        assert_eq!(
            fs::read(&en_file).ok().as_deref(),
            Some(en_payload.as_slice())
        );

        // Seed an older revision (10_000_001) and verify offline picks the highest (20_000_002)
        let old_win = cache_dir
            .join("designdata")
            .join("10000001")
            .join("Windows");
        let _ = fs::create_dir_all(&old_win);
        let old_srmi = build_srmi_v3(10_000_001, &dv_md5, dv_bytes.len() as u64);
        assert!(fs::write(old_win.join("M_DesignV.bytes"), &old_srmi).is_ok());
        assert!(fs::write(old_win.join(format!("DesignV_{dv_md5}.bytes")), &dv_bytes).is_ok());

        let mut offline_opts = opts;
        offline_opts.offline = true;
        let off = sync_design_data(&game_dir, &offline_opts);
        assert!(off.is_ok(), "Offline resolve failed: {off:?}");
        if let Ok(d) = off {
            assert_eq!(d.revision, 20_000_002);
            assert_eq!(d.ex_resource_url, None);
            assert_eq!(d.downloaded_files, 0);
            assert_eq!(d.cached_files, 3);
        }

        // Verify resolve_game_info returns both cached revisions sorted descending
        let info = resolve_game_info(&game_dir, &cache_dir);
        assert!(info.is_ok(), "resolve_game_info failed: {info:?}");
        if let Ok(gi) = info {
            assert_eq!(gi.dispatch_version, "OSPRODWin4.8.0");
            assert_eq!(gi.cached_revisions.len(), 2);
            assert_eq!(gi.cached_revisions[0].revision, 20_000_002);
            assert_eq!(
                gi.cached_revisions[0].available_cached_languages,
                vec!["en"]
            );
            assert_eq!(gi.cached_revisions[1].revision, 10_000_001);
            assert!(gi.to_json_pretty().is_ok());
        }

        let _ = server_handle.join();
    }

    #[test]
    fn test_md5_mismatch_cleans_up_part_file() {
        let bad_payload = b"wrong-bytes-not-matching-md5";
        let expected_md5 = md5_hex_bytes(b"some-other-expected-payload!");
        assert_eq!(bad_payload.len(), b"some-other-expected-payload!".len());

        let mut routes = HashMap::new();
        routes.insert("/bad.bytes".to_owned(), (200, bad_payload.to_vec()));
        // Download retries 3 times on MD5 mismatch
        let (base_url, handle) = spawn_mock_http_server(routes, 3);

        let tmp = TempDirGuard(make_temp_dir("md5_fail"));
        let dest = tmp.0.join("bad.bytes");
        let client = match DispatchClient::new() {
            Ok(c) => c,
            Err(e) => panic!("client build failed: {e}"),
        };

        let res = downloader::download_file_verified(
            &client,
            &format!("{base_url}/bad.bytes"),
            &dest,
            "bad.bytes",
            bad_payload.len() as u64,
            &expected_md5,
        );
        assert!(
            matches!(res, Err(DispatchError::Md5Mismatch { .. })),
            "expected Md5Mismatch, got {res:?}"
        );
        assert!(!dest.exists(), "corrupt destination file must not exist");
        assert!(
            !tmp.0.join("bad.bytes.part").exists(),
            "stale .part file must be cleaned up"
        );
        let _ = handle.join();
    }

    // -------------------------------------------------------------------------
    // Live Integration Tests against vendor/StarRail_4.7 (gracefully skipped if absent)
    // -------------------------------------------------------------------------

    #[test]
    fn test_live_star_rail_4_7_configs_dispatch_gateway_and_manifest() {
        let game_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vendor")
            .join("StarRail_4.7");
        if !game_dir.is_dir() {
            return;
        }

        // 1. Local BinaryVersion + ClientConfig
        let cc = ClientConfig::load_from_game_dir(&game_dir);
        assert!(
            cc.is_ok(),
            "ClientConfig::load_from_game_dir failed: {cc:?}"
        );
        let Ok(cc) = cc else {
            return;
        };
        assert_eq!(cc.channel_name, "OverSeaLive");
        assert_eq!(cc.script_defines, "OVERSEA_BUILD");
        assert!(
            cc.global_dispatch_url_list.len() >= 2,
            "expected os01 + os02 dispatch URLs"
        );
        assert!(cc.global_dispatch_url_list[0].contains("os01"));
        assert!(cc.global_dispatch_url_list[1].contains("os02"));

        let bv = BinaryVersion::load_from_game_dir(&game_dir);
        assert!(
            bv.is_ok(),
            "BinaryVersion::load_from_game_dir failed: {bv:?}"
        );
        let Ok(bv) = bv else {
            return;
        };
        assert_eq!(bv.revision, 17_006_872);
        assert_eq!(bv.client_version_string(), "4.7.0");
        assert_eq!(bv.dispatch_seed, "1404d25f6b");
        assert_eq!(bv.dispatch_version(&cc), "OSPRODWin4.7.0");

        // 2. Offline resolution test against pre-existing scratch DesignData cache if present
        let scratch_dd = Path::new(
            r"C:\Users\cabbage\.gemini\antigravity-cli\brain\ec989288-d553-49f9-a5dc-17877014554a\scratch\cdn_cache\DesignData",
        );
        if scratch_dd.is_dir() {
            let offline = resolve_offline_design_data(
                scratch_dd,
                &["en".to_owned(), "jp".to_owned(), "cn".to_owned()],
                false,
            );
            assert!(
                offline.is_ok(),
                "resolve_offline_design_data on scratch DesignData failed: {offline:?}"
            );
            if let Ok(od) = offline {
                assert_eq!(od.revision, 17_377_843);
                assert_eq!(od.downloaded_files, 0);
                assert!(od.cached_files >= 10);
                assert_eq!(od.ex_resource_url, None);
            }

            let info = resolve_game_info(&game_dir, scratch_dd);
            assert!(info.is_ok(), "resolve_game_info failed: {info:?}");
            if let Ok(gi) = info {
                assert_eq!(gi.dispatch_version, "OSPRODWin4.7.0");
                assert_eq!(gi.local_design_revision, Some(17_006_872));
                assert!(
                    !gi.cached_revisions.is_empty(),
                    "expected at least one cached revision"
                );
                assert_eq!(gi.cached_revisions[0].revision, 17_377_843);
            }
        }

        // 3. Live pre-login query_dispatch -> query_gateway -> M_DesignV.bytes (66 B)
        let client = DispatchClient::new();
        assert!(client.is_ok(), "DispatchClient::new failed: {client:?}");
        let Ok(client) = client else {
            return;
        };

        let dispatch = client.query_dispatch(&cc, &bv);
        assert!(dispatch.is_ok(), "live query_dispatch failed: {dispatch:?}");
        let Ok(dispatch) = dispatch else {
            return;
        };
        assert_eq!(dispatch.retcode, 0);
        assert!(
            !dispatch.regions.is_empty(),
            "expected at least one dispatch region"
        );

        let gateway = client.query_gateway(&dispatch, &bv, DEFAULT_REGION);
        assert!(gateway.is_ok(), "live query_gateway failed: {gateway:?}");
        let Ok(gateway) = gateway else {
            return;
        };
        assert_eq!(gateway.retcode, 0);
        assert!(gateway.ex_resource_url.starts_with("https://"));

        let m_url = format!(
            "{}/client/Windows/M_DesignV.bytes",
            gateway.ex_resource_url.trim_end_matches('/')
        );
        let m_bytes = client.get_bytes(&m_url);
        assert!(
            m_bytes.is_ok(),
            "live M_DesignV.bytes fetch failed: {m_bytes:?}"
        );
        if let Ok(raw) = m_bytes {
            let manifest = SrmiManifest::parse(&raw);
            assert!(manifest.is_ok(), "SrmiManifest::parse failed: {manifest:?}");
            if let Ok(m) = manifest {
                assert!(m.patch_version >= 17_377_843);
                assert_eq!(m.content_hash.to_hex_string().len(), 32);
                assert_ne!(m.content_hash, ByteHash16::default());
                assert!(m.file_size > 1_000_000);
            }
        }
    }
}
