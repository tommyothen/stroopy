use anyhow::Result;
use hyprland::event_listener::EventListener;
use std::sync::Mutex;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed,
    Released,
}

const RECORD_SUBMAP: &str = "murmur_record";

/// Spawns a thread that listens to Hyprland socket events and emits press/release
/// events for the configured submap ("murmur_record").
///
/// Hyprland fires multiple submap-changed events for a single user action
/// (e.g. murmur_record → reset → ""), so we track the previous state and only
/// emit on actual transitions IN/OUT of murmur_record.
pub fn spawn_listener() -> Result<mpsc::Receiver<HotkeyEvent>> {
    let (tx, rx) = mpsc::channel(16);

    std::thread::spawn(move || {
        let mut listener = EventListener::new();
        let prev_was_recording = Mutex::new(false);

        let tx_press = tx.clone();
        listener.add_sub_map_changed_handler(move |submap| {
            tracing::info!("Hyprland submap event: {:?}", submap);
            let now_recording = submap == RECORD_SUBMAP;
            let mut prev = prev_was_recording.lock().unwrap();
            if now_recording == *prev {
                tracing::debug!("  → no transition (prev={}), ignoring", *prev);
                return;
            }
            *prev = now_recording;
            let event = if now_recording {
                HotkeyEvent::Pressed
            } else {
                HotkeyEvent::Released
            };
            tracing::info!("  → emitting {:?}", event);
            let _ = tx_press.blocking_send(event);
        });

        if let Err(e) = listener.start_listener() {
            tracing::error!("Hyprland event listener failed: {}", e);
        }
    });

    Ok(rx)
}
