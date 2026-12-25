//! Passive, process-local measurements. No probes, raw events or peer labels.
use super::*;

#[derive(Default)]
pub(super) struct Health {
    connected: u64,
    opened: u64,
    closed: u64,
    failures: u64,
    last_close: Option<Instant>,
    last_packet: Option<Instant>,
    packet_kind: Option<&'static str>,
    packets: u64,
    online: Option<bool>,
    good: Option<bool>,
}

impl Health {
    pub fn opened(&mut self) {
        if self.connected == 0 {
            self.online = None;
            self.good = None;
            self.last_packet = None;
            self.packet_kind = None;
        }
        self.connected += 1;
        self.opened += 1;
    }
    pub fn closed(&mut self) {
        self.connected = self.connected.saturating_sub(1);
        self.closed += 1;
        self.last_close = Some(Instant::now());
    }
    pub fn failed(&mut self) {
        self.failures += 1;
    }
    pub fn observe(&mut self, frame: &Value) {
        let kind = match frame["post_type"].as_str() {
            Some("meta_event") if frame["meta_event_type"] == "heartbeat" => {
                if let Some(v) = frame["status"]["online"].as_bool() {
                    self.online = Some(v);
                }
                if let Some(v) = frame["status"]["good"].as_bool() {
                    self.good = Some(v);
                }
                "meta_event/heartbeat"
            }
            Some("meta_event") if frame["meta_event_type"] == "lifecycle" => "meta_event/lifecycle",
            Some("meta_event") => "meta_event",
            Some("message") if frame["message_type"] == "private" => "message/private",
            Some("message") if frame["message_type"] == "group" => "message/group",
            Some("message") => "message",
            Some("notice") if frame["notice_type"] == "bot_status" => {
                match frame["sub_type"].as_str() {
                    Some("online") => self.online = Some(true),
                    Some("offline") => self.online = Some(false),
                    _ => (),
                }
                "notice/bot_status"
            }
            Some("notice") => "notice",
            Some("request") => "request",
            _ => return,
        };
        self.packet_kind = Some(kind);
        self.last_packet = Some(Instant::now());
        self.packets += 1;
    }
}

impl Platform {
    pub(crate) fn health(&self) -> Value {
        let h = self.shared.health.lock().unwrap();
        let connected = h.connected > 0;
        let ago = h.last_packet.map(|at| at.elapsed().as_millis() as u64);
        let silent = connected && ago.is_some_and(|n| n > self.shared.silence_ms);
        let offline = h.online == Some(false) || (!connected && h.good == Some(false));
        let hint = if offline {
            Some("上游状态异常或账号离线。")
        } else if silent {
            Some("长时间未收到事件或心跳。")
        } else {
            None
        };
        json!({"mode":self.info["mode"],"connected":connected,"connections":h.connected,
            "opens":h.opened,"disconnects":h.closed,"connectFailures":h.failures,
            "lastDisconnectAgoMs":h.last_close.map(|at|at.elapsed().as_millis() as u64),
            "packets":h.packets,"lastPacketKind":h.packet_kind,"lastPacketAgoMs":ago,
            "accountOnline":h.online,"good":h.good,"goodSource":h.good.map(|_|"heartbeat"),
            "silent":silent,"degraded":offline||silent,"hint":hint})
    }

    pub(crate) fn public_config(&self) -> Value {
        json!({"ok":true,"readOnly":true,"onebot":{"mode":self.info["mode"],"preset":"custom",
            "port":self.info["port"],"hasToken":self.shared.auth.is_some(),
            "hasHttpToken":self.shared.http.is_some() && self.shared.auth.is_some(),
            "tokenInQuery":false,"silenceWarnMs":self.shared.silence_ms},
            "modes":["ws-reverse","ws","hybrid"],"health":self.health()})
    }
}
