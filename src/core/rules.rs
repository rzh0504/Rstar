//! Refresh rule metadata and update the providers referenced by RULE-SET entries.

use std::collections::HashSet;
use std::sync::{Arc, mpsc};

use super::parser::{parse_rule_providers, parse_rules};
use super::{Core, Event, Notice, NoticeKind, Shared, spawn_worker};
use crate::downloads::DownloadQueue;
use crate::model::redact_links;

impl Core {
    pub fn refresh_rules_now(&mut self) {
        self.spawn(|shared| refresh_rules(&shared));
    }

    pub fn update_rule_providers(&mut self) -> Result<(), String> {
        if self.updating_rules {
            return Ok(());
        }
        let Some(shared) = self.shared.clone().filter(|_| self.status.running) else {
            return Err("内核未运行，无法更新规则集".into());
        };
        let names = self
            .rules
            .iter()
            .filter(|rule| rule.kind == "RULE-SET")
            .map(|rule| rule.payload.clone())
            .collect();
        let profile = shared.runtime().active_id;
        if !spawn_worker(move || {
            let notice =
                update_providers(&shared, profile, names).unwrap_or_else(|message| Notice {
                    kind: NoticeKind::Error,
                    message: format!("更新规则集失败：{}", redact_links(&message)),
                });
            shared.emit(Event::RuleUpdateDone(notice));
        }) {
            return Err("系统资源不足，无法启动规则集更新".into());
        }
        self.updating_rules = true;
        Ok(())
    }
}

fn update_providers(
    shared: &Arc<Shared>,
    profile: u64,
    names: HashSet<String>,
) -> Result<Notice, String> {
    shared.ensure_running()?;
    // Inline rules have no provider endpoint. Use the live list even if the page is still loading.
    let providers = parse_rule_providers(&shared.api.get_providers_rules()?);
    let mut queue = DownloadQueue::default();
    let (tx, rx) = mpsc::channel();
    let mut total = 0;
    for provider in providers {
        if !names.contains(&provider.name) || provider.vehicle_type.eq_ignore_ascii_case("inline") {
            continue;
        }
        total += 1;
        let name = provider.name.clone();
        let shared = shared.clone();
        let sender = tx.clone();
        if !queue.submit(move || {
            if shared.ensure_running().is_err() || shared.runtime().active_id != profile {
                return;
            }
            let result = shared.api.update_rule_provider(&name);
            let _ = sender.send((name, result));
        }) {
            let _ = tx.send((provider.name, Err("无法启动下载任务".into())));
        }
    }
    drop(queue);
    drop(tx);
    if total == 0 {
        return Ok(Notice {
            kind: NoticeKind::Info,
            message: "没有可更新的规则集".into(),
        });
    }
    let mut success = 0;
    let mut first_error = None;
    for (name, result) in rx {
        match result {
            Ok(()) => success += 1,
            Err(e) => {
                first_error.get_or_insert_with(|| format!("{name}：{}", redact_links(&e)));
            }
        }
    }
    shared.ensure_running()?;
    if shared.runtime().active_id != profile {
        return Err("订阅已切换，已取消剩余更新".into());
    }
    refresh_providers(shared);
    if success == total {
        Ok(Notice {
            kind: NoticeKind::Success,
            message: format!("已更新 {total} 个规则集"),
        })
    } else {
        let failed = total - success;
        let detail = first_error.unwrap_or_else(|| "更新任务已中断".into());
        Ok(Notice {
            kind: if success == 0 {
                NoticeKind::Error
            } else {
                NoticeKind::Warning
            },
            message: format!("规则集更新成功 {success} 个，失败 {failed} 个。{detail}"),
        })
    }
}

pub(super) fn refresh_rules(shared: &Shared) {
    match shared.api.get_rules() {
        Ok(value) => shared.emit(Event::Rules(parse_rules(&value))),
        Err(e) => {
            shared.emit(Event::Toast {
                message: format!("读取规则失败：{e}"),
                kind: NoticeKind::Error,
            });
            return;
        }
    }
    refresh_providers(shared);
}

fn refresh_providers(shared: &Shared) {
    match shared.api.get_providers_rules() {
        Ok(value) => shared.emit(Event::RuleProviders(parse_rule_providers(&value))),
        Err(e) => shared.emit(Event::Toast {
            message: format!("读取规则集信息失败：{e}"),
            kind: NoticeKind::Error,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::profiles;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn updates_referenced_providers_once_and_refreshes_after_partial_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut runtime = profiles::test_runtime();
        runtime.controller_port = listener.local_addr().unwrap().port();
        let (tx, rx) = mpsc::channel();
        let mut core = Core::new_for_test();
        core.shared = Some(core.new_shared(Default::default(), tx, runtime, None));
        core.status.running = true;
        core.rx = Some(rx);
        core.rules = parse_rules(&serde_json::json!({"rules": [
            {"type":"RuleSet", "payload":"测试 A"},
            {"type":"RuleSet", "payload":"测试 A"},
            {"type":"RuleSet", "payload":"local"},
            {"type":"RuleSet", "payload":"embedded"},
            {"type":"Domain", "payload":"unused"}
        ]}));
        let server = thread::spawn(move || {
            let mut puts = HashSet::new();
            for i in 0..4 {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&socket);
                let mut line = String::new();
                request.read_line(&mut line).unwrap();
                let path = line.trim_end().strip_suffix(" HTTP/1.1").unwrap();
                let (status, body) = match (i, path) {
                    (0, "GET /providers/rules") => (
                        "200 OK",
                        r#"{"providers":{"测试 A":{"vehicleType":"HTTP"},"local":{"vehicleType":"File"},"unused":{}}}"#,
                    ),
                    (1 | 2, "PUT /providers/rules/%E6%B5%8B%E8%AF%95%20A") => {
                        ("204 No Content", "")
                    }
                    (1 | 2, "PUT /providers/rules/local") => {
                        ("503 Unavailable", r#"{"message":"failed"}"#)
                    }
                    (3, "GET /providers/rules") => (
                        "200 OK",
                        r#"{"providers":{"测试 A":{"ruleCount":3,"updatedAt":"2026-12-31T12:00:00Z"}}}"#,
                    ),
                    _ => panic!("unexpected request {path}"),
                };
                if path.starts_with("PUT") {
                    assert!(puts.insert(path.to_owned()));
                }
                for header in request.lines() {
                    if header.unwrap().is_empty() {
                        break;
                    }
                }
                if i == 3 {
                    write!(socket, "HTTP/1.1 {status}\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n", body.len()).unwrap();
                } else {
                    write!(
                        socket,
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .unwrap();
                }
            }
        });
        core.update_rule_providers().unwrap();
        assert!(core.updating_rules);
        core.update_rule_providers().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut notices = Vec::new();
        while core.updating_rules {
            assert!(Instant::now() < deadline, "rule update timed out");
            notices.extend(core.process());
            thread::sleep(Duration::from_millis(5));
        }
        server.join().unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, NoticeKind::Warning);
        assert!(notices[0].message.contains("local"));
        assert_eq!(core.rule_providers[0].rule_count, 3);
        assert!(core.rule_providers[0].updated_secs > 0);
    }
}
