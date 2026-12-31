//! Decode Concord API responses into the client's model.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

use super::{BUILTIN_PROXIES, ConfigView};
use crate::model::*;

pub(super) fn parse_configs(value: &Value) -> Result<ConfigView, String> {
    let mixed_port = value
        .get("mixed-port")
        .and_then(Value::as_u64)
        .filter(|p| (1..=65535).contains(p))
        .ok_or_else(|| "内核未返回有效的混合端口".to_string())?;
    Ok(ConfigView {
        mode: value
            .get("mode")
            .and_then(Value::as_str)
            .and_then(Mode::from_api)
            .unwrap_or(Mode::Rule),
        mixed_port: mixed_port as u32,
        allow_lan: value
            .get("allow-lan")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        tun: value
            .pointer("/tun/enable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub(super) fn parse_proxies(value: &Value) -> (Vec<ProxyGroup>, u32) {
    let Some(map) = value.get("proxies").and_then(Value::as_object) else {
        return (Vec::new(), 0);
    };
    let history_delay = |name: &str| -> Delay {
        let Some(history) = map
            .get(name)
            .and_then(|entry| entry.get("history"))
            .and_then(Value::as_array)
        else {
            return Delay::Untested;
        };
        let Some(delay) = history
            .last()
            .and_then(|entry| entry.get("delay"))
            .and_then(Value::as_u64)
        else {
            return Delay::Untested;
        };
        Delay::from_ms(delay)
    };
    let mut groups = Vec::new();
    let mut nodes = HashSet::new();
    for (name, entry) in map {
        if let Some(all) = entry.get("all").and_then(Value::as_array) {
            let hidden = entry
                .get("hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if hidden && name != "GLOBAL" {
                continue;
            }
            let now = entry.get("now").and_then(Value::as_str).unwrap_or("");
            let mut members = Vec::new();
            let mut selected = 0usize;
            for member in all.iter().filter_map(Value::as_str) {
                let member_entry = map.get(member);
                let proto = if member_entry.is_some_and(|m| m.get("all").is_some()) {
                    "分组".to_string()
                } else {
                    proto_label(
                        member_entry
                            .and_then(|m| m.get("type"))
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    )
                };
                let flag = |key: &str| {
                    member_entry
                        .and_then(|m| m.get(key))
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                };
                let mut tags = Vec::new();
                for (key, label) in [
                    ("udp", "UDP"),
                    ("xudp", "XUDP"),
                    ("tfo", "TFO"),
                    ("mptcp", "MPTCP"),
                    ("smux", "SMUX"),
                ] {
                    if flag(key) {
                        tags.push(label);
                    }
                }
                members.push(ProxyNode {
                    name: member.to_string(),
                    proto,
                    tags,
                    delay: history_delay(member),
                });
                if member == now {
                    selected = members.len() - 1;
                }
            }
            if members.is_empty() {
                continue;
            }
            let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
            let fixed = entry
                .get("fixed")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let icon = entry
                .get("icon")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            groups.push(ProxyGroup {
                name: name.clone(),
                kind: GroupKind::from_api(kind),
                nodes: members,
                selected,
                fixed,
                icon,
            });
        } else if !BUILTIN_PROXIES.contains(&name.as_str()) {
            nodes.insert(name.clone());
        }
    }
    (groups, nodes.len() as u32)
}

pub(super) fn parse_rules(value: &Value) -> Vec<RuleEntry> {
    let mut out = Vec::new();
    let Some(items) = value.get("rules").and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let kind = rule_kind_label(item.get("type").and_then(Value::as_str).unwrap_or(""));
        let payload = item.get("payload").and_then(Value::as_str).unwrap_or("");
        let target = item.get("proxy").and_then(Value::as_str).unwrap_or("");
        out.push(RuleEntry {
            kind,
            payload: if payload.is_empty() {
                "—".into()
            } else {
                payload.to_string()
            },
            target: target.to_string(),
        });
    }
    out
}

pub(super) fn parse_rule_providers(value: &Value) -> Vec<RuleProvider> {
    let Some(map) = value.get("providers").and_then(Value::as_object) else {
        return Vec::new();
    };
    map.iter()
        .map(|(name, item)| RuleProvider {
            name: name.clone(),
            behavior: item
                .get("behavior")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            vehicle_type: item
                .get("vehicleType")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            rule_count: item.get("ruleCount").and_then(Value::as_u64).unwrap_or(0) as u32,
            updated_secs: item
                .get("updatedAt")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_secs)
                .unwrap_or(0),
        })
        .collect()
}

fn rule_kind_label(api: &str) -> String {
    match api {
        "Domain" => "DOMAIN".into(),
        "DomainSuffix" => "DOMAIN-SUFFIX".into(),
        "DomainKeyword" => "DOMAIN-KEYWORD".into(),
        "DomainRegex" => "DOMAIN-REGEX".into(),
        "GeoSite" => "GEOSITE".into(),
        "GeoIP" => "GEOIP".into(),
        "IPCIDR" => "IP-CIDR".into(),
        "SrcIPCIDR" => "SRC-IP-CIDR".into(),
        "ProcessName" | "Process" => "PROCESS-NAME".into(),
        "Match" => "MATCH".into(),
        "RuleSet" => "RULE-SET".into(),
        other => {
            let mut out = String::new();
            for (i, ch) in other.chars().enumerate() {
                if ch.is_ascii_uppercase() && i > 0 {
                    out.push('-');
                }
                out.push(ch.to_ascii_uppercase());
            }
            out
        }
    }
}

pub(super) fn parse_connections(value: &Value) -> (Vec<Connection>, u64) {
    let memory = value.get("memory").and_then(Value::as_u64).unwrap_or(0);
    let mut out = Vec::new();
    let Some(items) = value.get("connections").and_then(Value::as_array) else {
        return (out, memory);
    };
    for item in items {
        let id = match item.get("id") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Number(num)) => num.to_string(),
            _ => continue,
        };
        let meta = item.get("metadata").cloned().unwrap_or(Value::Null);
        let get = |key: &str| meta.get(key).and_then(Value::as_str).unwrap_or("");
        let host_raw = get("host");
        let sniff = get("sniffHost");
        let dest_ip = get("destinationIP");
        let dest_port = get("destinationPort");
        let host = if !host_raw.is_empty() {
            host_raw.to_string()
        } else if !sniff.is_empty() {
            sniff.to_string()
        } else {
            dest_ip.to_string()
        };
        let dest = if dest_port.is_empty() {
            dest_ip.to_string()
        } else {
            format!("{dest_ip}:{dest_port}")
        };
        let net = Net::from_api(get("network"));
        let rule_kind = rule_kind_label(item.get("rule").and_then(Value::as_str).unwrap_or(""));
        let rule_payload = item
            .get("rulePayload")
            .and_then(Value::as_str)
            .unwrap_or("");
        let rule = if rule_payload.is_empty() {
            rule_kind
        } else {
            format!("{rule_kind},{rule_payload}")
        };
        let chains: Vec<&str> = item
            .get("chains")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let chain = if chains.is_empty() {
            "—".into()
        } else {
            chains.iter().rev().copied().collect::<Vec<_>>().join(" → ")
        };
        let process = {
            let name = get("process");
            if !name.is_empty() {
                name.to_string()
            } else {
                let path = get("processPath");
                if path.is_empty() {
                    "—".into()
                } else {
                    Path::new(path)
                        .file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.to_string())
                }
            }
        };
        let up = item.get("upload").and_then(Value::as_u64).unwrap_or(0);
        let down = item.get("download").and_then(Value::as_u64).unwrap_or(0);
        let start_secs = item
            .get("start")
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_secs)
            .unwrap_or_else(now_unix);
        out.push(Connection {
            id,
            host,
            dest,
            net,
            rule,
            chain,
            process,
            up,
            down,
            start_secs,
        });
    }
    (out, memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_invalid_port_never_defaults_to_7890() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"mixed-port":0}),
            serde_json::json!({"mixed-port":65536}),
        ] {
            assert!(parse_configs(&value).is_err());
        }
    }

    #[test]
    fn maps_proxy_groups_and_nodes() {
        let value: Value = serde_json::from_str(
            r#"{"proxies":{
                "DIRECT":{"name":"DIRECT","type":"Direct","history":[]},
                "hk":{"name":"hk","type":"Vless","udp":true,"xudp":true,"history":[{"time":"t","delay":42}]},
                "dead":{"name":"dead","type":"Shadowsocks","history":[{"time":"t","delay":0}]},
                "Auto":{"name":"Auto","type":"URLTest","now":"hk","fixed":"hk","all":["hk"]},
                "GLOBAL":{"name":"GLOBAL","type":"Selector","now":"hk","hidden":true,"all":["DIRECT","hk"]},
                "Proxy":{"name":"Proxy","type":"Selector","now":"hk","icon":"https://example.com/icon.png","all":["hk","dead","DIRECT"]}
            }}"#,
        )
        .unwrap();
        let (groups, nodes) = parse_proxies(&value);
        assert_eq!(nodes, 2);
        assert_eq!(groups.len(), 3);
        let auto = groups.iter().find(|g| g.name == "Auto").unwrap();
        assert_eq!(auto.kind, GroupKind::UrlTest);
        assert_eq!(auto.fixed, "hk");
        let global = groups.iter().find(|g| g.name == "GLOBAL").unwrap();
        assert_eq!(global.kind, GroupKind::Selector);
        assert_eq!(global.selected, 1);
        assert_eq!(global.nodes.len(), 2);
        let group = groups.iter().find(|g| g.name == "Proxy").unwrap();
        assert_eq!(group.selected, 0);
        assert_eq!(group.icon, "https://example.com/icon.png");
        assert_eq!(group.nodes[0].proto, "Vless");
        assert_eq!(group.nodes[0].tags, ["UDP", "XUDP"]);
        assert_eq!(group.nodes[0].delay, Delay::Ms(42));
        assert_eq!(group.nodes[1].proto, "SS");
        assert!(group.nodes[1].tags.is_empty());
        assert_eq!(group.nodes[1].delay, Delay::Timeout);
        assert_eq!(group.nodes[2].delay, Delay::Untested);
    }

    #[test]
    fn parses_rule_providers() {
        let value: Value = serde_json::from_str(
            r#"{"providers":{"test":{"behavior":"Classical","format":"YamlRule","name":"test","ruleCount":2,"type":"Rule","vehicleType":"File","updatedAt":"2026-12-24T15:59:47.309Z"}}}"#,
        )
        .unwrap();
        let providers = parse_rule_providers(&value);
        assert_eq!(providers.len(), 1);
        let p = &providers[0];
        assert_eq!(p.name, "test");
        assert_eq!(p.behavior, "Classical");
        assert_eq!(p.vehicle_type, "File");
        assert_eq!(p.rule_count, 2);
        assert_eq!(
            p.updated_secs,
            parse_rfc3339_secs("2026-12-24T15:59:47Z").unwrap()
        );
    }
}
