use crate::config::{LuaScriptEntry, MacroMouseButton};
use crate::input;
use chrono::Local;
use crossbeam_channel::{unbounded, Sender};
use mlua::{Function, Lua, MultiValue, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_LOG_LINES: usize = 300;

#[derive(Debug, Clone)]
pub struct LuaLogEntry {
    pub timestamp: String,
    pub is_error: bool,
    pub message: String,
}

enum LuaCommand {
    LoadScripts(Vec<LuaScriptEntry>),
    DispatchEvent { event: String, arg: i64 },
    RunManualScript { name: String, source: String },
}

/// Embedded Lua 5.4 runtime running in a dedicated worker thread.
/// Implements Logitech G-Series compatible API from Section 2.5 of the spec.
pub struct LuaRuntime {
    tx: Sender<LuaCommand>,
    cancel_flag: Arc<AtomicBool>,
    logs: Arc<Mutex<VecDeque<LuaLogEntry>>>,
}

impl LuaRuntime {
    pub fn new() -> Self {
        let (tx, rx) = unbounded::<LuaCommand>();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES)));

        let worker_cancel = Arc::clone(&cancel_flag);
        let worker_logs = Arc::clone(&logs);

        std::thread::spawn(move || {
            let mut active_vms: Vec<(String, Lua)> = Vec::new();

            while let Ok(cmd) = rx.recv() {
                match cmd {
                    LuaCommand::LoadScripts(scripts) => {
                        worker_cancel.store(false, Ordering::SeqCst);
                        active_vms.clear();
                        for entry in scripts.into_iter().filter(|s| s.enabled) {
                            let source = if !entry.source.trim().is_empty() {
                                entry.source.clone()
                            } else if let Some(ref p) = entry.path {
                                std::fs::read_to_string(p).unwrap_or_default()
                            } else {
                                String::new()
                            };
                            if source.trim().is_empty() {
                                continue;
                            }
                            match create_lua_vm(
                                &entry.name,
                                &source,
                                Arc::clone(&worker_logs),
                                Arc::clone(&worker_cancel),
                            ) {
                                Ok(lua) => {
                                    push_log(
                                        &worker_logs,
                                        false,
                                        format!("Скрипт «{}» загружен.", entry.name),
                                    );
                                    active_vms.push((entry.name, lua));
                                }
                                Err(err) => {
                                    push_log(
                                        &worker_logs,
                                        true,
                                        format!("Ошибка загрузки «{}»: {}", entry.name, err),
                                    );
                                }
                            }
                        }
                    }
                    LuaCommand::DispatchEvent { event, arg } => {
                        for (name, lua) in &active_vms {
                            if worker_cancel.load(Ordering::SeqCst) {
                                break;
                            }
                            if let Ok(on_event) = lua.globals().get::<Function>("OnEvent") {
                                if let Err(e) = on_event.call::<()>((event.as_str(), arg)) {
                                    push_log(
                                        &worker_logs,
                                        true,
                                        format!("[{}] OnEvent error: {}", name, e),
                                    );
                                }
                            }
                        }
                    }
                    LuaCommand::RunManualScript { name, source } => {
                        worker_cancel.store(false, Ordering::SeqCst);
                        match create_lua_vm(
                            &name,
                            &source,
                            Arc::clone(&worker_logs),
                            Arc::clone(&worker_cancel),
                        ) {
                            Ok(lua) => {
                                push_log(
                                    &worker_logs,
                                    false,
                                    format!("Тест скрипта «{}»: синтаксис OK.", name),
                                );
                                if let Ok(on_event) = lua.globals().get::<Function>("OnEvent") {
                                    if let Err(e) = on_event.call::<()>(("PROFILE_ACTIVATED", 0i64))
                                    {
                                        push_log(
                                            &worker_logs,
                                            true,
                                            format!("[{}] Runtime error: {}", name, e),
                                        );
                                    }
                                }
                            }
                            Err(err) => {
                                push_log(
                                    &worker_logs,
                                    true,
                                    format!("Ошибка скрипта «{}»: {}", name, err),
                                );
                            }
                        }
                    }
                }
            }
        });

        Self {
            tx,
            cancel_flag,
            logs,
        }
    }

    pub fn load_scripts(&self, scripts: Vec<LuaScriptEntry>) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        let _ = self.tx.send(LuaCommand::LoadScripts(scripts));
    }

    pub fn dispatch_event(&self, event: &str, arg: i64) {
        let _ = self.tx.send(LuaCommand::DispatchEvent {
            event: event.to_string(),
            arg,
        });
    }

    pub fn run_test_script(&self, name: String, source: String) {
        let _ = self.tx.send(LuaCommand::RunManualScript { name, source });
    }

    pub fn logs_snapshot(&self) -> Vec<LuaLogEntry> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }

    pub fn clear_logs(&self) {
        self.logs.lock().unwrap().clear();
    }
}

fn push_log(logs: &Arc<Mutex<VecDeque<LuaLogEntry>>>, is_error: bool, message: String) {
    let mut guard = logs.lock().unwrap();
    if guard.len() >= MAX_LOG_LINES {
        guard.pop_front();
    }
    guard.push_back(LuaLogEntry {
        timestamp: Local::now().format("%H:%M:%S").to_string(),
        is_error,
        message: message.trim_end_matches('\n').to_string(),
    });
}

fn create_lua_vm(
    script_name: &str,
    source: &str,
    logs: Arc<Mutex<VecDeque<LuaLogEntry>>>,
    cancel: Arc<AtomicBool>,
) -> Result<Lua, String> {
    let lua = Lua::new();
    let globals = lua.globals();

    // OutputLogMessage(format, ...)
    {
        let logs_c = Arc::clone(&logs);
        let sname = script_name.to_string();
        let func = lua
            .create_function(move |lua_ctx, args: MultiValue| {
                let mut iter = args.into_iter();
                let fmt_str = match iter.next() {
                    Some(Value::String(s)) => s.to_str().map(|x| x.to_string()).unwrap_or_default(),
                    Some(other) => format!("{:?}", other),
                    None => String::new(),
                };
                let rest: Vec<Value> = iter.collect();
                let rendered = if rest.is_empty() {
                    fmt_str
                } else {
                    // Use Lua's native string.format for authentic %s / %d / %.2f formatting
                    let string_tbl: mlua::Table = lua_ctx.globals().get("string")?;
                    let format_fn: Function = string_tbl.get("format")?;
                    let mut call_args = MultiValue::new();
                    call_args.push_back(Value::String(lua_ctx.create_string(&fmt_str)?));
                    for v in rest {
                        call_args.push_back(v);
                    }
                    format_fn
                        .call::<String>(call_args)
                        .unwrap_or_else(|_| fmt_str)
                };
                push_log(&logs_c, false, format!("[{}] {}", sname, rendered));
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals
            .set("OutputLogMessage", func)
            .map_err(|e| e.to_string())?;
    }

    // PressKey(...)
    {
        let func = lua
            .create_function(|_, keys: MultiValue| {
                for v in keys {
                    if let Value::String(s) = v {
                        if let Ok(name) = s.to_str() {
                            input::send_key_down(&name);
                        }
                    }
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals.set("PressKey", func).map_err(|e| e.to_string())?;
    }

    // ReleaseKey(...)
    {
        let func = lua
            .create_function(|_, keys: MultiValue| {
                for v in keys {
                    if let Value::String(s) = v {
                        if let Ok(name) = s.to_str() {
                            input::send_key_up(&name);
                        }
                    }
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals.set("ReleaseKey", func).map_err(|e| e.to_string())?;
    }

    // PressAndReleaseKey(...)
    {
        let func = lua
            .create_function(|_, keys: MultiValue| {
                for v in keys {
                    if let Value::String(s) = v {
                        if let Ok(name) = s.to_str() {
                            input::send_key_tap(&name);
                        }
                    }
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals
            .set("PressAndReleaseKey", func)
            .map_err(|e| e.to_string())?;
    }

    // PressMouseButton(btn)
    {
        let func = lua
            .create_function(|_, btn: u8| {
                if let Some(m) = lua_btn_to_mouse(btn) {
                    input::send_mouse_button(m, true);
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals
            .set("PressMouseButton", func)
            .map_err(|e| e.to_string())?;
    }

    // ReleaseMouseButton(btn)
    {
        let func = lua
            .create_function(|_, btn: u8| {
                if let Some(m) = lua_btn_to_mouse(btn) {
                    input::send_mouse_button(m, false);
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals
            .set("ReleaseMouseButton", func)
            .map_err(|e| e.to_string())?;
    }

    // MoveMouseRelative(dx, dy)
    {
        let func = lua
            .create_function(|_, (dx, dy): (i32, i32)| {
                input::send_mouse_move_relative(dx, dy);
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals
            .set("MoveMouseRelative", func)
            .map_err(|e| e.to_string())?;
    }

    // Sleep(ms)
    {
        let cancel_c = Arc::clone(&cancel);
        let func = lua
            .create_function(move |_, ms: u64| {
                let deadline = Instant::now() + Duration::from_millis(ms.min(60_000));
                while Instant::now() < deadline {
                    if cancel_c.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        globals.set("Sleep", func).map_err(|e| e.to_string())?;
    }

    // IsMouseButtonPressed(btn)
    {
        let func = lua
            .create_function(|_, btn: u8| Ok(input::is_mouse_button_pressed_os(btn)))
            .map_err(|e| e.to_string())?;
        globals
            .set("IsMouseButtonPressed", func)
            .map_err(|e| e.to_string())?;
    }

    // IsModifierPressed(mod_name)
    {
        let func = lua
            .create_function(|_, name: String| Ok(input::is_modifier_pressed_os(&name)))
            .map_err(|e| e.to_string())?;
        globals
            .set("IsModifierPressed", func)
            .map_err(|e| e.to_string())?;
    }

    lua.load(source)
        .set_name(script_name)
        .exec()
        .map_err(|e| e.to_string())?;

    Ok(lua)
}

fn lua_btn_to_mouse(btn: u8) -> Option<MacroMouseButton> {
    match btn {
        1 => Some(MacroMouseButton::Left),
        2 => Some(MacroMouseButton::Right),
        3 => Some(MacroMouseButton::Middle),
        4 => Some(MacroMouseButton::Back),
        5 => Some(MacroMouseButton::Forward),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lua_script_execution_and_logging() {
        let rt = LuaRuntime::new();
        let entry = LuaScriptEntry {
            id: "test".to_string(),
            name: "test.lua".to_string(),
            enabled: true,
            path: None,
            source: r#"
                function OnEvent(event, arg)
                    OutputLogMessage("Got %s with %d", event, arg)
                end
            "#
            .to_string(),
        };
        rt.load_scripts(vec![entry]);
        rt.dispatch_event("PROFILE_ACTIVATED", 42);
        std::thread::sleep(Duration::from_millis(120));
        let logs = rt.logs_snapshot();
        assert!(
            logs.iter().any(|l| l.message.contains("Got PROFILE_ACTIVATED with 42")),
            "Expected formatted log message, got: {:?}",
            logs
        );
    }
}
