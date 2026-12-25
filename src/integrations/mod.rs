use crate::config::{IntegrationAction, IntegrationsConfig};
use crate::input;
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tungstenite::Message;

/// Executes an optional third-party integration action (Discord hotkey or OBS WebSocket v5 RPC)
/// in a detached background thread so mouse input handling never stalls.
pub fn execute_integration(action: IntegrationAction, cfg: IntegrationsConfig) {
    std::thread::spawn(move || match action {
        IntegrationAction::DiscordToggleMute => {
            input::send_shortcut_string(&cfg.discord_mute_shortcut);
        }
        IntegrationAction::DiscordToggleDeafen => {
            input::send_shortcut_string(&cfg.discord_deafen_shortcut);
        }
        IntegrationAction::ObsToggleRecord => {
            if let Err(e) = send_obs_v5_request(&cfg.obs_websocket_url, &cfg.obs_password, "ToggleRecord") {
                log::warn!("OBS ToggleRecord failed: {}", e);
            }
        }
        IntegrationAction::ObsToggleStream => {
            if let Err(e) = send_obs_v5_request(&cfg.obs_websocket_url, &cfg.obs_password, "ToggleStream") {
                log::warn!("OBS ToggleStream failed: {}", e);
            }
        }
        IntegrationAction::ObsSaveReplayBuffer => {
            if let Err(e) = send_obs_v5_request(&cfg.obs_websocket_url, &cfg.obs_password, "SaveReplayBuffer") {
                log::warn!("OBS SaveReplayBuffer failed: {}", e);
            }
        }
    });
}

/// Sends a single OBS WebSocket v5 request (handles op 0 Hello, op 1 Identify + SHA256 auth, op 6 Request).
fn send_obs_v5_request(url: &str, password: &str, request_type: &str) -> Result<(), String> {
    let (mut socket, _) = tungstenite::connect(url)
        .map_err(|e| format!("Не удалось подключиться к OBS WebSocket ({}): {}", url, e))?;

    // 1. Read Hello (op: 0)
    let hello_msg = socket
        .read()
        .map_err(|e| format!("OBS Hello read error: {}", e))?;
    let hello_text = hello_msg.to_text().map_err(|e| e.to_string())?;
    let hello_json: Value = serde_json::from_str(hello_text).map_err(|e| e.to_string())?;

    let auth_header = if let Some(auth_obj) = hello_json.pointer("/d/authentication") {
        let challenge = auth_obj
            .get("challenge")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let salt = auth_obj.get("salt").and_then(|v| v.as_str()).unwrap_or("");
        Some(compute_obs_auth(password, salt, challenge))
    } else {
        None
    };

    // 2. Send Identify (op: 1)
    let mut d = json!({ "rpcVersion": 1 });
    if let Some(auth) = auth_header {
        d["authentication"] = Value::String(auth);
    }
    let identify = json!({ "op": 1, "d": d });
    socket
        .send(Message::Text(identify.to_string()))
        .map_err(|e| format!("OBS Identify send error: {}", e))?;

    // 3. Read Identified (op: 2)
    let _ = socket
        .read()
        .map_err(|e| format!("OBS Identified read error: {}", e))?;

    // 4. Send Request (op: 6)
    let req = json!({
        "op": 6,
        "d": {
            "requestType": request_type,
            "requestId": "herotune-req-1"
        }
    });
    socket
        .send(Message::Text(req.to_string()))
        .map_err(|e| format!("OBS Request send error: {}", e))?;

    let _ = socket.read();
    let _ = socket.close(None);
    Ok(())
}

fn compute_obs_auth(password: &str, salt: &str, challenge: &str) -> String {
    let mut h1 = Sha256::new();
    h1.update(password.as_bytes());
    h1.update(salt.as_bytes());
    let secret_b64 = base64::engine::general_purpose::STANDARD.encode(h1.finalize());

    let mut h2 = Sha256::new();
    h2.update(secret_b64.as_bytes());
    h2.update(challenge.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(h2.finalize())
}
