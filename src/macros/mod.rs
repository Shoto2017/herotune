use crate::config::{MacroDef, MacroMode, MacroStep};
use crate::input;
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Executes macros in dedicated threads so HID++ event processing is never blocked.
pub struct MacroEngine {
    /// Active running macro cancellation flags keyed by `macro_id`.
    active: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
}

impl Default for MacroEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl MacroEngine {
    pub fn new() -> Self {
        Self {
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn on_button_press(&self, macro_def: MacroDef) {
        let id = macro_def.id.clone();

        match macro_def.mode {
            MacroMode::NoRepeat => {
                let stop = Arc::new(AtomicBool::new(false));
                self.replace_active(&id, Arc::clone(&stop));
                let active_ref = Arc::clone(&self.active);
                std::thread::spawn(move || {
                    run_steps(&macro_def.steps, &stop);
                    active_ref.lock().unwrap().remove(&id);
                });
            }
            MacroMode::RepeatWhileHolding => {
                let stop = Arc::new(AtomicBool::new(false));
                self.replace_active(&id, Arc::clone(&stop));
                let active_ref = Arc::clone(&self.active);
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        run_steps(&macro_def.steps, &stop);
                        if macro_def.steps.is_empty() {
                            break;
                        }
                        // Prevent busy spin if user defined zero delays
                        if !has_delay(&macro_def.steps) {
                            sleep_interruptible(15, &stop);
                        }
                    }
                    active_ref.lock().unwrap().remove(&id);
                });
            }
            MacroMode::Toggle => {
                let mut map = self.active.lock().unwrap();
                if let Some(existing) = map.remove(&id) {
                    existing.store(true, Ordering::SeqCst);
                    return;
                }
                let stop = Arc::new(AtomicBool::new(false));
                map.insert(id.clone(), Arc::clone(&stop));
                drop(map);

                let active_ref = Arc::clone(&self.active);
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        run_steps(&macro_def.steps, &stop);
                        if macro_def.steps.is_empty() {
                            break;
                        }
                        if !has_delay(&macro_def.steps) {
                            sleep_interruptible(15, &stop);
                        }
                    }
                    active_ref.lock().unwrap().remove(&id);
                });
            }
            MacroMode::Sequence => {
                let stop = Arc::new(AtomicBool::new(false));
                self.replace_active(&id, Arc::clone(&stop));
                let active_ref = Arc::clone(&self.active);
                std::thread::spawn(move || {
                    let press_steps = if !macro_def.on_press.is_empty() {
                        &macro_def.on_press
                    } else {
                        &macro_def.steps
                    };
                    run_steps(press_steps, &stop);

                    while !stop.load(Ordering::SeqCst) && !macro_def.while_holding.is_empty() {
                        run_steps(&macro_def.while_holding, &stop);
                        if !has_delay(&macro_def.while_holding) {
                            sleep_interruptible(15, &stop);
                        }
                    }

                    // Always run on_release after button release (use a fresh non-cancelled flag)
                    let release_flag = AtomicBool::new(false);
                    run_steps(&macro_def.on_release, &release_flag);
                    active_ref.lock().unwrap().remove(&id);
                });
            }
        }
    }

    pub fn on_button_release(&self, macro_def: &MacroDef) {
        match macro_def.mode {
            MacroMode::RepeatWhileHolding | MacroMode::Sequence => {
                if let Some(flag) = self.active.lock().unwrap().get(&macro_def.id) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            MacroMode::NoRepeat | MacroMode::Toggle => {}
        }
    }

    pub fn stop_all(&self) {
        let mut map = self.active.lock().unwrap();
        for (_, flag) in map.drain() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn replace_active(&self, id: &str, stop: Arc<AtomicBool>) {
        let mut map = self.active.lock().unwrap();
        if let Some(prev) = map.insert(id.to_string(), stop) {
            prev.store(true, Ordering::SeqCst);
        }
    }
}

fn has_delay(steps: &[MacroStep]) -> bool {
    steps
        .iter()
        .any(|s| matches!(s, MacroStep::Delay { ms } if *ms > 0))
}

fn run_steps(steps: &[MacroStep], stop: &AtomicBool) {
    for step in steps {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        match step {
            MacroStep::KeyDown { code } => input::send_key_down(code),
            MacroStep::KeyUp { code } => input::send_key_up(code),
            MacroStep::MouseDown { button } => input::send_mouse_button(*button, true),
            MacroStep::MouseUp { button } => input::send_mouse_button(*button, false),
            MacroStep::Text { value } => input::send_unicode_text(value),
            MacroStep::Delay { ms } => sleep_interruptible(*ms, stop),
            MacroStep::SystemCommand { command, args } => {
                if !command.trim().is_empty() {
                    let mut cmd = Command::new(command);
                    for a in args.split_whitespace() {
                        cmd.arg(a);
                    }
                    let _ = cmd.spawn();
                }
            }
        }
    }
}

fn sleep_interruptible(ms: u32, stop: &AtomicBool) {
    let target = Instant::now() + Duration::from_millis(ms as u64);
    while Instant::now() < target {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let rem = target.saturating_duration_since(Instant::now());
        if rem > Duration::from_millis(2) {
            std::thread::sleep(Duration::from_millis(2));
        } else {
            std::thread::yield_now();
        }
    }
}
