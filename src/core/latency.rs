//! Proxy latency probes and bounded per-batch workers.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;

use super::{Api, BUILTIN_PROXIES, Core, Event, Shared, spawn_worker};
use crate::model::{Delay, ProxyGroup};

const TEST_URL: &str = "http://www.gstatic.com/generate_204";
const TEST_TIMEOUT_MS: u32 = 5000;

impl Core {
    pub fn test_group(&mut self, group: &str) {
        if self.testing.contains(group) {
            return;
        }
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let Some(entry) = self.groups.iter().find(|g| g.name == group) else {
            return;
        };
        let nodes = testable_nodes(entry);
        if nodes.is_empty() {
            return;
        }
        self.testing.insert(group.to_string());
        for node in &nodes {
            self.testing_nodes.insert(node.clone());
        }
        spawn_test_task(shared, vec![group.to_string()], nodes);
    }

    pub fn test_all(&mut self) {
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let mut groups = Vec::new();
        let mut nodes = Vec::new();
        let mut seen = HashSet::new();
        for entry in &self.groups {
            if self.testing.contains(&entry.name) {
                continue;
            }
            groups.push(entry.name.clone());
            for node in testable_nodes(entry) {
                if seen.insert(node.clone()) {
                    nodes.push(node);
                }
            }
        }
        if groups.is_empty() || nodes.is_empty() {
            return;
        }
        for group in &groups {
            self.testing.insert(group.clone());
        }
        for node in &nodes {
            self.testing_nodes.insert(node.clone());
        }
        spawn_test_task(shared, groups, nodes);
    }
}

fn testable_nodes(group: &ProxyGroup) -> Vec<String> {
    group
        .nodes
        .iter()
        .filter(|node| {
            node.proto != "分组"
                && (!BUILTIN_PROXIES.contains(&node.name.as_str()) || node.name == "DIRECT")
        })
        .map(|node| node.name.clone())
        .collect()
}

const TEST_CONCURRENCY: usize = 16;

fn spawn_test_task(shared: Arc<Shared>, groups: Vec<String>, nodes: Vec<String>) {
    let cleanup_nodes = nodes.clone();
    let fail_shared = shared.clone();
    let fail_groups = groups.clone();
    let fail_nodes = cleanup_nodes.clone();
    if !spawn_worker(move || {
        let queue = Arc::new(Mutex::new(VecDeque::from(nodes)));
        let fatal = Arc::new(Mutex::new(None::<String>));
        let aborted = Arc::new(AtomicBool::new(false));
        let workers = queue
            .lock()
            .map(|q| q.len())
            .unwrap_or(0)
            .min(TEST_CONCURRENCY);
        let mut handles = Vec::new();
        for _ in 0..workers {
            let shared = shared.clone();
            let queue = queue.clone();
            let fatal = fatal.clone();
            let aborted = aborted.clone();
            if let Ok(handle) = thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn(move || {
                    loop {
                        if shared.stop.load(Ordering::Relaxed) || aborted.load(Ordering::Relaxed) {
                            break;
                        }
                        let next = queue.lock().ok().and_then(|mut q| q.pop_front());
                        let Some(node) = next else {
                            break;
                        };
                        match probe_node_delay(&shared.api, &node) {
                            Ok(delay) => shared.emit(Event::TestNode { node, delay }),
                            Err(message) => {
                                if let Ok(mut guard) = fatal.lock()
                                    && guard.is_none()
                                {
                                    *guard = Some(message);
                                }
                                aborted.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                })
            {
                handles.push(handle);
            }
        }
        for handle in handles {
            let _ = handle.join();
        }
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let error = fatal.lock().ok().and_then(|mut guard| guard.take());
        shared.emit(Event::TestDone {
            groups,
            nodes: cleanup_nodes,
            error,
        });
    }) {
        fail_shared.emit(Event::TestDone {
            groups: fail_groups,
            nodes: fail_nodes,
            error: Some("系统资源不足，无法启动测速任务".into()),
        });
    }
}

fn probe_node_delay(api: &Api, node: &str) -> Result<Delay, String> {
    retry_timeout(|| match api.proxy_delay(node, TEST_TIMEOUT_MS, TEST_URL) {
        Ok(value) => parse_node_delay(&value),
        Err(message) => {
            if is_transport_error(&message) {
                Err(message)
            } else {
                Ok(Delay::Timeout)
            }
        }
    })
}

fn retry_timeout(mut probe: impl FnMut() -> Result<Delay, String>) -> Result<Delay, String> {
    match probe()? {
        Delay::Timeout => probe(),
        delay => Ok(delay),
    }
}

fn parse_node_delay(value: &Value) -> Result<Delay, String> {
    if value.get("message").and_then(Value::as_str).is_some() {
        return Ok(Delay::Timeout);
    }
    let delay = value
        .get("delay")
        .and_then(Value::as_u64)
        .ok_or_else(|| "测速响应格式异常".to_string())?;
    Ok(Delay::from_ms(delay))
}

fn is_transport_error(message: &str) -> bool {
    message.starts_with("无法连接内核 API")
        || message.starts_with("发送请求失败")
        || message.starts_with("读取响应失败")
        || message.starts_with("无效的 HTTP")
        || message.starts_with("分块响应被截断")
        || message.starts_with("无效的分块长度")
        || message.starts_with("解析响应失败")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_node_delay_result() {
        let ok: Value = serde_json::from_str(r#"{"delay":120}"#).unwrap();
        let zero: Value = serde_json::from_str(r#"{"delay":0}"#).unwrap();
        let err: Value = serde_json::from_str(r#"{"message":"timeout"}"#).unwrap();
        let malformed: Value = serde_json::from_str("{}").unwrap();
        assert_eq!(parse_node_delay(&ok).unwrap(), Delay::Ms(120));
        assert_eq!(parse_node_delay(&zero).unwrap(), Delay::Timeout);
        assert_eq!(parse_node_delay(&err).unwrap(), Delay::Timeout);
        assert!(parse_node_delay(&malformed).is_err());
    }

    #[test]
    fn retries_timeout_once() {
        let mut calls = 0;
        let delay = retry_timeout(|| {
            calls += 1;
            if calls == 1 {
                Ok(Delay::Timeout)
            } else {
                Ok(Delay::Ms(88))
            }
        })
        .unwrap();
        assert_eq!(delay, Delay::Ms(88));
        assert_eq!(calls, 2);

        let mut calls = 0;
        let delay = retry_timeout(|| {
            calls += 1;
            Ok(Delay::Timeout)
        })
        .unwrap();
        assert_eq!(delay, Delay::Timeout);
        assert_eq!(calls, 2);

        let mut calls = 0;
        let result: Result<Delay, String> = retry_timeout(|| {
            calls += 1;
            Err("fatal".into())
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
