//! The recent calls cloud apps made through the remote front door, for the settings card's
//! "recent calls" list. Each entry is the time, the client's name and the tool's name. The
//! arguments and the result are never kept.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// How many calls the log keeps. The oldest goes first.
pub const RECENT_CALLS: usize = 200;

/// One successful tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCall {
    pub at_unix_ms: i64,
    pub client_name: String,
    pub tool: String,
}

/// A ring of the last [`RECENT_CALLS`] successful remote tool calls. Clones share one ring.
#[derive(Debug, Clone, Default)]
pub struct RemoteCallLog {
    calls: Arc<Mutex<VecDeque<RemoteCall>>>,
}

impl RemoteCallLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, at_unix_ms: i64, client_name: &str, tool: &str) {
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        while calls.len() >= RECENT_CALLS {
            calls.pop_front();
        }
        calls.push_back(RemoteCall { at_unix_ms, client_name: client_name.to_string(), tool: tool.to_string() });
    }

    /// The calls, newest first.
    pub fn recent(&self) -> Vec<RemoteCall> {
        let calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        calls.iter().rev().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_keeps_the_last_200_newest_first() {
        let log = RemoteCallLog::new();
        for i in 0..(RECENT_CALLS as i64 + 5) {
            log.record(i, "Claude", "search_memory");
        }
        let recent = log.recent();
        assert_eq!(recent.len(), RECENT_CALLS);
        assert_eq!(recent[0].at_unix_ms, RECENT_CALLS as i64 + 4);
        assert_eq!(recent.last().unwrap().at_unix_ms, 5);
        let shared = log.clone();
        shared.record(1_000, "Claude", "get_meeting");
        assert_eq!(log.recent()[0].tool, "get_meeting", "clones share one ring");
    }
}
