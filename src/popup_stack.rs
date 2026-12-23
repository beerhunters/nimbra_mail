//! Vertical slot allocator for floating top-right popup windows (meeting alerts and
//! fallback mail notification banners) so concurrent popups stack cleanly instead of
//! overlapping each other.

use std::sync::{LazyLock, Mutex};

/// Each slot tracks `(active, height_pt)` so popups stack tightly regardless of height.
static SLOTS: LazyLock<Mutex<Vec<(usize, f32)>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static NEXT_TOKEN: LazyLock<Mutex<usize>> = LazyLock::new(|| Mutex::new(1));

pub struct PopupSlot {
    token: usize,
    pub top_offset: f32,
}

impl PopupSlot {
    /// Reserves the lowest free vertical offset (in unscaled design points) for a popup
    /// card of height `card_h`. Released automatically on drop.
    pub fn acquire(card_h: f32) -> Self {
        let token = {
            let mut next = NEXT_TOKEN.lock().unwrap_or_else(|e| e.into_inner());
            let t = *next;
            *next = next.wrapping_add(1).max(1);
            t
        };
        let mut slots = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        let top_offset: f32 = slots.iter().map(|(_, h)| *h + 8.).sum();
        slots.push((token, card_h));
        Self { token, top_offset }
    }
}

impl Drop for PopupSlot {
    fn drop(&mut self) {
        if let Ok(mut slots) = SLOTS.lock() {
            slots.retain(|(t, _)| *t != self.token);
        }
    }
}
