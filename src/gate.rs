//! An on/off switch a background thread can sleep on: it costs no wake-ups while off.

use std::sync::{Condvar, Mutex};

#[derive(Default)]
pub struct Gate {
    on: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    pub fn set(&self, on: bool) {
        if let Ok(mut v) = self.on.lock() {
            if *v != on {
                *v = on;
                self.changed.notify_all();
            }
        }
    }

    pub fn is_on(&self) -> bool {
        self.on.lock().map(|v| *v).unwrap_or(false)
    }

    /// Sleep until the gate is on.
    pub fn wait_on(&self) {
        let Ok(mut v) = self.on.lock() else { return };
        while !*v {
            match self.changed.wait(v) {
                Ok(next) => v = next,
                Err(_) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_sleeping_thread_wakes_when_switched_on() {
        let g = Arc::new(Gate::default());
        let g2 = g.clone();
        let t = std::thread::spawn(move || { g2.wait_on(); true });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!t.is_finished());
        g.set(true);
        assert!(t.join().unwrap());
        assert!(g.is_on());
    }
}
