use crate::disk::{self, Fault, R};
use serde_json::{json, Value as V};
use sha2::{Digest, Sha256};

// Length-prefix raw strings so even large drafts need no escaping or temporary buffer.
fn hash_str(hash: &mut Sha256, s: &str) {
    hash.update(b"s");
    hash.update((s.len() as u64).to_be_bytes());
    hash.update(s.as_bytes());
}

fn hash_value(hash: &mut Sha256, value: &V) {
    match value {
        V::Object(map) => {
            hash.update(b"{");
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            for (key, value) in entries {
                hash_str(hash, key);
                hash_value(hash, value);
            }
            hash.update(b"}");
        }
        V::Array(items) => {
            hash.update(b"[");
            for item in items {
                hash_value(hash, item);
            }
            hash.update(b"]");
        }
        V::String(s) => hash_str(hash, s),
        // serde_json considers the two floating-point zeros equal.
        V::Number(n) if n.is_f64() && n.as_f64() == Some(0.0) => hash.update(b"0.0,"),
        _ => {
            hash.update(value.to_string());
            hash.update(b",");
        }
    }
}

fn digest(cmd: &str, input: &V) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash_str(&mut hash, cmd);
    hash_value(&mut hash, input);
    hash.finalize().into()
}

fn without(object: &V, key: &str) -> V {
    object
        .as_object()
        .expect("IPC response object")
        .iter()
        .filter(|(k, _)| *k != key)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

pub(super) fn encode(cmd: &str, input: &V, result: &Result<V, V>) -> Vec<u8> {
    let mut bytes = digest(cmd, input).to_vec();
    let compact;
    let stored = match (cmd, result) {
        ("content_write", Ok(reply)) => {
            let mut envelope = without(reply, "data");
            let mut data = without(&reply["data"], "content");
            // After disk::decode strips leading BOMs, only CRLF conversion can
            // change text. Mixed newlines may also have been saved verbatim.
            let crlf = input["content"]["text"].as_str().is_some_and(|s| {
                reply["data"]["content"]["text"].as_str() != Some(s.trim_start_matches('\u{feff}'))
            });
            data["content"] = V::Bool(crlf);
            envelope["data"] = data;
            compact = Ok(envelope);
            &compact
        }
        _ => result,
    };
    serde_json::to_writer(&mut bytes, stored).expect("serialize IPC result");
    bytes
}

fn invalid_receipt() -> Fault {
    Fault("INTERNAL", "无法读取本次会话的请求回执".into())
}

fn restore_content(content: &V, crlf: bool) -> R<V> {
    let kind = content["kind"].as_str().ok_or_else(invalid_receipt)?;
    let raw = content[kind].as_str().ok_or_else(invalid_receipt)?;
    let value = match kind {
        "url" => disk::url(raw)?,
        "text" => {
            let text = raw.trim_start_matches('\u{feff}');
            if crlf {
                let mut out = String::with_capacity(text.len());
                for ch in text.chars() {
                    if ch == '\n' && !out.ends_with('\r') {
                        out.push('\r');
                    }
                    out.push(ch);
                }
                out
            } else {
                text.to_owned()
            }
        }
        _ => return Err(invalid_receipt()),
    };
    let mut restored = json!({"kind": kind});
    restored[kind] = V::String(value);
    Ok(restored)
}

pub(super) fn replay(bytes: &[u8], cmd: &str, input: &V) -> R<Result<V, V>> {
    let (saved, payload) = bytes.split_at_checked(32).ok_or_else(invalid_receipt)?;
    if saved != digest(cmd, input) {
        return disk::err("REQUEST_REUSED", "请求标识已使用");
    }
    let mut result: Result<V, V> =
        serde_json::from_slice(payload).map_err(|_| invalid_receipt())?;
    if let ("content_write", Ok(reply)) = (cmd, &mut result) {
        let crlf = reply["data"]["content"]
            .as_bool()
            .ok_or_else(invalid_receipt)?;
        reply["data"]["content"] = restore_content(&input["content"], crlf)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRITE: &str = "content_write";

    fn write(content: V, saved: V) -> (V, Result<V, V>) {
        let mut input = json!({
            "sessionId":"s", "nodeId":"n", "expectedVersion":3, "contentVersion":"old"
        });
        input["content"] = content;
        let mut reply = json!({"apiVersion":1, "requestId":"r", "data":{
            "revision":18, "node":{"id":"n","version":4}, "contentVersion":"new-key-abc"
        }});
        reply["data"]["content"] = saved;
        (input, Ok(reply))
    }

    fn reused(bytes: &[u8], cmd: &str, input: &V) {
        assert_eq!(replay(bytes, cmd, input).unwrap_err().0, "REQUEST_REUSED");
    }

    #[test]
    fn large_write_keeps_versions_without_storing_text() {
        let content = json!({"kind":"text","text":"private-draft---".repeat(131072)});
        let (mut input, result) = write(content.clone(), content);
        let bytes = encode(WRITE, &input, &result);
        assert!(bytes.len() < 512);
        assert!(!bytes.windows(13).any(|s| s == b"private-draft"));
        assert_eq!(replay(&bytes, WRITE, &input).unwrap(), result);
        reused(&bytes, "node_title", &input);
        input["expectedVersion"] = json!(4);
        reused(&bytes, WRITE, &input);
        input["expectedVersion"] = json!(3);
        input["contentVersion"] = json!("new-key-abc");
        reused(&bytes, WRITE, &input);
    }

    #[test]
    fn text_replays_exact_save_and_decode_rules() {
        for (raw, saved) in [
            ("", ""),
            ("\u{feff}\u{feff}", ""),
            ("\u{feff}甲\r\n乙\n\0\r", "甲\r\n乙\n\0\r"),
            ("\u{feff}\u{feff}甲\r\n乙\n\0\r", "甲\r\n乙\r\n\0\r"),
            ("\r\r\n\n\u{feff}\r", "\r\r\n\r\n\u{feff}\r"),
        ] {
            let (mut input, result) = write(
                json!({"kind":"text","text":raw}),
                json!({"kind":"text","text":saved}),
            );
            let bytes = encode(WRITE, &input, &result);
            assert_eq!(replay(&bytes, WRITE, &input).unwrap(), result);
            input["content"]["text"] = json!(format!("\u{feff}{raw}"));
            reused(&bytes, WRITE, &input);
        }
    }

    #[test]
    fn url_is_canonicalized_only_after_verification() {
        let (mut input, result) = write(
            json!({"kind":"url","url":"HTTPS://Private.Example:443/a/../b c"}),
            json!({"kind":"url","url":"https://private.example/b%20c"}),
        );
        let bytes = encode(WRITE, &input, &result);
        assert!(!bytes
            .windows(15)
            .any(|s| s.eq_ignore_ascii_case(b"private.example")));
        assert_eq!(replay(&bytes, WRITE, &input).unwrap(), result);
        input["content"]["url"] = json!("https://private.example/b%20c");
        reused(&bytes, WRITE, &input);
    }

    #[test]
    fn failure_preserves_the_envelope_without_decoding_invalid_content() {
        let input = json!({"content":{"kind":"url","url":"bad".repeat(8192)}});
        let result = Err(json!({"requestId":"r","apiVersion":1,"error":{
            "code":"INVALID_ARGUMENT","message":"网址无效","retryable":false,"details":[null,1]
        }}));
        let bytes = encode(WRITE, &input, &result);
        assert!(bytes.len() < 512);
        assert_eq!(replay(&bytes, WRITE, &input).unwrap(), result);
        reused(&bytes, WRITE, &V::Null);
    }

    #[test]
    fn object_order_is_irrelevant_but_types_order_and_boundaries_matter() {
        let cmd = "project_pick_open";
        let result = Ok(json!({"requestId":"r","apiVersion":1,"data":null}));
        let input = json!({"z":false,"a":[{"x":null,"y":"\0\""},1,23,-0.0]});
        let retry = json!({"a":[{"y":"\0\"","x":null},1,23,0.0],"z":false});
        let bytes = encode(cmd, &input, &result);
        assert_eq!(replay(&bytes, cmd, &retry).unwrap(), result);
        for items in [
            json!([{"x":null,"y":"\0\""},12,3,0.0]),
            json!([{"x":null,"y":"\0\""},23,1,0.0]),
            json!([{"x":null,"y":"\0\""},1,23,0]),
            json!([{"y":"\0\""},1,23,0.0]),
        ] {
            reused(&bytes, cmd, &json!({"a":items,"z":false}));
        }
        for truncated in [&bytes[..10], &bytes[..bytes.len() - 1]] {
            assert_eq!(replay(truncated, cmd, &input).unwrap_err().0, "INTERNAL");
        }
    }
}
