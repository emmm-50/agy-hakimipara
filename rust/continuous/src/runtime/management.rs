//! Operator-only bindings to the already authorized model and gateway.
//! Credentials stay in the launch configuration, never in a form, reply or
//! profile update. All message delivery remains owned by the normal host.
use super::*;
use crate::platform::admin::config;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;

fn only(v: &Value, fields: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| fields.contains(&k.as_str())))
}

fn respond(tx: Option<Response>, answer: Result<Value>) -> Result<()> {
    if let Some(tx) = tx {
        let _ = tx.try_send(answer.map(|v| v.to_string()));
        Ok(())
    } else {
        output(
            &answer
                .unwrap_or_else(|e| json!({"ok":false,"error":e}))
                .to_string(),
        )
    }
}

impl Runtime<'_> {
    pub(super) fn manage(
        &mut self,
        req: &Value,
        tx: &mut Option<Response>,
        now: i64,
    ) -> Option<Result<()>> {
        if req["op"] != "console" {
            return None;
        }
        let request = &req["request"];
        let path = request["path"].as_str()?;
        if !matches!(
            path,
            "/api/onebot/config"
                | "/api/onebot/test"
                | "/api/onebot/reset"
                | "/api/agy/config"
                | "/api/test-send"
        ) {
            return None;
        }
        let answer = (|| -> Result<Option<Value>> {
            let empty = json!({});
            let body = request.get("body").unwrap_or(&empty);
            if !only(req, &["op", "request"])
                || !only(request, &["method", "path", "query", "body"])
                || !only(request.get("query").unwrap_or(&empty), &[])
                || !body.is_object()
            {
                return Err("invalid_console_request");
            }
            if request["method"] == "GET" {
                if !self.host.service_console("canReadStatus", "", false) {
                    return Err("console_denied");
                }
                if body != &empty {
                    return Err("invalid_console_request");
                }
                return match path {
                    "/api/onebot/config" => Ok(Some(self.gateway_view())),
                    "/api/agy/config" => Ok(Some(self.engine_view())),
                    _ => Err("method_not_allowed"),
                };
            }
            if request["method"] != "POST" {
                return Err("method_not_allowed");
            }
            if path == "/api/test-send" {
                return self.test_send(body, tx, now);
            }
            if path == "/api/agy/config" {
                if !self.host.service_console("canManageRuntime", "", false) {
                    return Err("console_denied");
                }
                return self.set_engine(body).map(Some);
            }
            if !self.host.service_console("canManageGateway", "", false) {
                return Err("console_denied");
            }
            if path == "/api/onebot/reset" {
                if body != &empty {
                    return Err("invalid_platform_config");
                }
                self.replace_gateway(Value::Null)?;
                return Ok(Some(self.gateway_view()));
            }
            let mut patch = body.clone();
            // Fill omitted values from live state, but validate any dial
            // address against immutable launch authority, never the browser.
            let live = config(&empty, &self.gateway_live)?;
            for (k, v) in live.as_object().unwrap() {
                if patch.get(k).is_none() {
                    patch[k] = v.clone()
                }
            }
            let next = config(&patch, &self.gateway_cfg)?;
            if path == "/api/onebot/test" {
                let platform = self.platform.as_ref().ok_or("platform_not_configured")?;
                if next != live {
                    return Err("save_gateway_before_test");
                }
                let reader = platform.reader();
                if let Some(reply) = tx.as_ref().cloned() {
                    thread::Builder::new()
                        .name("gateway-probe".into())
                        .spawn(move || {
                            let _ = respond(Some(reply), reader.probe());
                        })
                        .map_err(|_| "platform_thread_failed")?;
                    tx.take();
                    return Ok(None);
                }
                return reader.probe().map(Some);
            }
            if self.platform.is_none() || next != live {
                self.replace_gateway(next)?;
            }
            Ok(Some(self.gateway_view()))
        })();
        Some(match answer {
            Ok(None) => Ok(()),
            Ok(Some(value)) => respond(tx.take(), Ok(value)),
            Err(e) => respond(tx.take(), Err(e)),
        })
    }

    fn gateway_view(&self) -> Value {
        let p = self.platform.as_ref();
        let info = p.map(Platform::info).unwrap_or_default();
        let mode = info["mode"].as_str().unwrap_or("ws-reverse");
        let path = info["reversePath"].as_str().unwrap_or("/onebot/v11/ws");
        let reverse = p.is_some() && self.gateway_live.get("wsUrl").is_none();
        let port = info["port"].as_u64().unwrap_or(0);
        let health = p
            .map(Platform::health)
            .unwrap_or_else(|| json!({"connected":false,"connections":0}));
        let mut data=p.map(Platform::public_config).unwrap_or_else(||json!({
            "ok":true,"modes":["ws-reverse","ws","hybrid"],
            "onebot":{"mode":mode,"preset":"custom","hasToken":false,"hasHttpToken":false,"tokenInQuery":false}
        }));
        data["onebot"]["reversePath"] = path.into();
        let mut modes = vec!["ws-reverse"];
        for (k, mode) in [("wsUrl", "ws"), ("httpUrl", "hybrid")] {
            let authorized = self.gateway_cfg[k].as_str().unwrap_or("");
            if !authorized.is_empty() {
                modes.push(mode)
            }
            data["onebot"][k] = self.gateway_live[k].as_str().unwrap_or(authorized).into();
        }
        data["modes"] = json!(modes);
        data["readOnly"] = (!self.host.service_console("canManageGateway", "", false)).into();
        data["configured"] = p.is_some().into();
        // The legacy form uses consolePort to build its reverse WS preview.
        // Never route that preview to the HTTP console.
        data["consolePort"] = port.into();
        data["reverseWsUrl"] = if reverse {
            format!("ws://127.0.0.1:{port}{path}").into()
        } else {
            "".into()
        };
        data["transport"] = json!({"mode":mode,"connected":health["connected"],"port":port});
        data["health"] = health;
        if self.host.service_console("canReadStatus", "", false) {
            data["agy"] = self.engine_view()
        }
        data
    }

    fn idle_for_change(&self) -> Result<()> {
        if self.host.active()
            || self.services.working()
            || !self.queries.is_empty()
            || !self.management_pending.is_empty()
            || !self.pending.is_empty()
        {
            Err("session_busy")
        } else {
            Ok(())
        }
    }

    fn replace_gateway(&mut self, mut next: Value) -> Result<()> {
        self.idle_for_change()?;
        if self.console.as_ref().and_then(Console::relay).is_some() {
            return Err("shared_listener_requires_restart");
        }
        if !next.is_null() && self.gateway_cfg["enabled"] == false {
            return Err("platform_disabled");
        }
        let epoch = self.gateway_epoch.wrapping_add(1);
        let enabled = Arc::new(AtomicBool::new(false));
        let staged = if next.is_null() {
            None
        } else {
            let mut private = next.clone();
            if let Some(secret) = self.gateway_cfg.get("_auth") {
                private["_auth"] = secret.clone()
            }
            let handle = self.handle.clone();
            let active = enabled.clone();
            Some(Platform::start(
                &private,
                &self.config["policy"]["selfUserId"],
                self.managed && !self.synthetic,
                None,
                move |v| {
                    if active.load(Ordering::Acquire) {
                        handle.emit(Event::Gateway(epoch, v));
                    }
                },
            )?)
        };
        // Stage the transport first. On bind or persistence failure the
        // previous connection remains the only active event source.
        if self.managed {
            crate::standalone::persist_gateway(&next).map_err(|_| "settings_store_failed")?
        }
        self.gateway_epoch = epoch;
        self.gateway_live = next.take();
        let previous = std::mem::replace(&mut self.platform, staged);
        enabled.store(true, Ordering::Release);
        if self.managed {
            output(&json!({"event":"gateway_changed","onebot":self.platform.as_ref().map(Platform::info)}).to_string())?;
        }
        if let Some(previous) = previous {
            // A peer can be blocked waiting for this owner's input queue.
            // Its destructor joins workers, so never run it on the owner.
            let _ = thread::Builder::new()
                .name("gateway-retire".into())
                .spawn(move || drop(previous));
        }
        Ok(())
    }

    fn can_select_engine(&self) -> bool {
        self.managed
            && self.host.service_console("canManageRuntime", "", false)
            && self.host.service_console("canManageModels", "", false)
            && self.host.service_console("canReadStatus", "", false)
    }

    fn engine_view(&self) -> Value {
        let pool = self.pool.as_ref();
        let info = pool.map(model::Pool::info).unwrap_or_default();
        let binary = pool.map(model::Pool::binary);
        let exists = binary.is_some_and(Path::is_file);
        let path = binary.and_then(Path::to_str).unwrap_or("");
        let (name, mode) = match pool.map(model::Pool::backend) {
            Some(model::Backend::Agy) => (
                "agy-cli",
                if info["mode"] == "print" {
                    "agy-cli"
                } else {
                    "auto"
                },
            ),
            Some(backend) => (backend.name(), backend.name()),
            None => ("unconfigured", "auto"),
        };
        let read_only = pool.is_some_and(|p| p.backend() != model::Backend::Agy)
            || !self.host.service_console("canManageRuntime", "", false);
        json!({"ok":true,"configured":pool.is_some(),"readOnly":read_only,
            "backendMode":mode,"activeBackend":name,"backend":info["backend"],
            "choices":self.engines.choices,"pending":self.engines.pending,"canSelect":self.can_select_engine(),
            "clientLsConnected":false,"clientLsAddress":"","binaryPath":path,"resolvedBinaryPath":path,
            "configuredPath":path,"binaryExists":exists,"mode":info["mode"],"model":info["model"],
            "effort":info["effort"],"running":pool.is_some_and(model::Pool::connected)})
    }
    fn set_engine(&mut self, body: &Value) -> Result<Value> {
        if body.get("backend").is_some() || body.get("discard").is_some() {
            if !self.can_select_engine() {
                return Err("console_denied");
            }
            let current = self
                .pool
                .as_ref()
                .map(model::Pool::info)
                .unwrap_or_default();
            self.engines.select(body, &current)?;
            return Ok(self.engine_view());
        }
        if !only(body, &["backendMode", "binaryPath"]) {
            return Err("invalid_model_request");
        }
        let pool = self.pool.as_ref().ok_or("model_not_configured")?;
        if body
            .get("binaryPath")
            .is_some_and(|p| p != "" && p.as_str() != pool.binary().to_str())
        {
            return Err("model_binary_denied");
        }
        if !pool.binary().is_file() {
            return Err("invalid_model_binary");
        }
        if pool.backend() != model::Backend::Agy {
            return Err("backend_profile_required");
        }
        let stream = match body["backendMode"].as_str() {
            Some("auto") => true,
            Some("agy-cli") => false,
            Some("client-ls") => return Err("client_ls_unavailable"),
            _ => return Err("invalid_model_mode"),
        };
        if stream != (pool.info()["mode"] == "stream") {
            self.idle_for_change()?;
            if self.managed {
                crate::standalone::persist_stream(stream).map_err(|_| "settings_store_failed")?
            }
            self.pool.as_mut().unwrap().set_stream(stream);
        }
        Ok(self.engine_view())
    }

    fn test_send(
        &mut self,
        body: &Value,
        tx: &mut Option<Response>,
        now: i64,
    ) -> Result<Option<Value>> {
        if !only(body, &["kind", "id", "message"]) {
            return Err("invalid_send_request");
        }
        let kind = body["kind"]
            .as_str()
            .filter(|x| matches!(*x, "group" | "private"))
            .ok_or("invalid_scope")?;
        let id = match &body["id"] {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => return Err("invalid_scope"),
        };
        let key = format!("{kind}:{id}");
        if !self.host.service_console("canTestSend", &key, true) {
            return Err("console_denied");
        }
        let text = body["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 16384)
            .ok_or("invalid_message")?;
        if hakimi_continuous::sensitive_text(text)
            || self.gateway_cfg["_auth"]
                .as_str()
                .is_some_and(|s| !s.is_empty() && text.contains(s))
        {
            return Err("unsafe_settings_text");
        }
        if self.platform.is_none() {
            return Err("platform_not_configured");
        }
        let out = self.host.service_send(&key, "test-send", text, now)?;
        let turn = out
            .effects
            .iter()
            .find(|e| e.value["type"] == "send" && e.value["key"] == key)
            .and_then(|e| e.value["turnId"].as_str())
            .ok_or("send_denied")?;
        let answer = if let Some(reply) = tx.take() {
            self.management_pending.insert(turn.to_owned(), reply);
            None
        } else {
            Some(json!({"ok":true,"status":"awaiting_confirmation","turnId":turn,"key":key}))
        };
        self.effects(&out, now);
        Ok(answer)
    }
}
