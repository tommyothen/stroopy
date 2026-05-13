//! The iced_layershell application — a bottom-anchored recording indicator.

use iced::widget::{container, Canvas};
use iced::{Color, Element, Length, Task, Theme as IcedTheme};
use iced_layershell::reexport::{Anchor, KeyboardInteractivity, Layer};
use iced_layershell::settings::{LayerShellSettings, Settings, StartMode};
use iced_layershell::to_layer_message;

use murmur_core::config::{Config, OverlayAnchor};
use murmur_core::ipc::Event as IpcEvent;
use murmur_core::theme::Theme;

use crate::spectrum::SpectrumProgram;

const HEIGHT: u32 = 88;

#[derive(Debug, Clone, PartialEq)]
pub enum OverlayState {
    Hidden,
    Recording,
    Processing,
}

pub struct App {
    pub state: OverlayState,
    /// Currently rendered bar values — smoothly interpolated.
    pub bands: Vec<f32>,
    /// Where bands are lerping toward (set on AudioLevels events).
    pub target_bands: Vec<f32>,
    pub anim_phase: f32,
    pub theme: Theme,
    pub config: Config,
}

impl App {
    fn new(config: Config) -> Self {
        let theme = murmur_core::theme::load(&config.overlay.theme);
        let n = theme.overlay.bar_count as usize;
        Self {
            state: OverlayState::Hidden,
            bands: vec![0.0; n],
            target_bands: vec![0.0; n],
            anim_phase: 0.0,
            theme,
            config,
        }
    }
}

#[to_layer_message]
#[derive(Debug, Clone)]
pub enum Message {
    Ipc(IpcEvent),
    AnimTick,
    ConfigReloaded,
    IpcDisconnected,
}

fn namespace() -> String {
    String::from("murmur-overlay")
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::Ipc(event) => {
            tracing::info!("ipc event: {:?}", event);
            match event {
                IpcEvent::Idle => {
                    app.state = OverlayState::Hidden;
                    app.bands.iter_mut().for_each(|b| *b = 0.0);
                    app.target_bands.iter_mut().for_each(|b| *b = 0.0);
                }
                IpcEvent::Recording { .. } => {
                    app.state = OverlayState::Recording;
                    tracing::info!("→ state = Recording");
                }
                IpcEvent::AudioLevels { bands } => {
                    if app.state == OverlayState::Recording {
                        let target = app.theme.overlay.bar_count as usize;
                        app.target_bands = resample_bands(&bands, target);
                    }
                }
                IpcEvent::Processing => {
                    app.state = OverlayState::Processing;
                }
                IpcEvent::Done { .. } => {
                    // Brief flash before going hidden — handled by Idle that follows
                }
                IpcEvent::Error { message } => {
                    tracing::warn!("daemon error: {}", message);
                    app.state = OverlayState::Hidden;
                }
                IpcEvent::ConfigReloaded => {
                    // Reload our local copy too
                    if let Ok(raw) = std::fs::read_to_string(crate::config_path()) {
                        if let Ok(cfg) = toml::from_str::<Config>(&raw) {
                            app.theme = murmur_core::theme::load(&cfg.overlay.theme);
                            app.bands.resize(app.theme.overlay.bar_count as usize, 0.0);
                            app.target_bands
                                .resize(app.theme.overlay.bar_count as usize, 0.0);
                            app.config = cfg;
                        }
                    }
                }
            }
        }
        Message::AnimTick => {
            app.anim_phase = (app.anim_phase + 0.06) % (std::f32::consts::PI * 2.0);
            if app.state == OverlayState::Recording {
                // Lerp displayed bars toward target — gives fluid motion
                // between 30Hz IPC ticks and the 60Hz render loop.
                if app.bands.len() != app.target_bands.len() {
                    app.bands.resize(app.target_bands.len(), 0.0);
                }
                let rise = 0.32; // softer attack
                let fall = 0.14; // slower release for less jitter
                for (b, t) in app.bands.iter_mut().zip(app.target_bands.iter()) {
                    let factor = if *t > *b { rise } else { fall };
                    *b += (*t - *b) * factor;
                }
            } else {
                // Decay to silence when not recording
                for b in app.bands.iter_mut() {
                    *b *= 0.85;
                }
            }
        }
        Message::ConfigReloaded => {
            if let Ok(raw) = std::fs::read_to_string(crate::config_path()) {
                if let Ok(cfg) = toml::from_str::<Config>(&raw) {
                    app.theme = murmur_core::theme::load(&cfg.overlay.theme);
                    app.bands.resize(app.theme.overlay.bar_count as usize, 0.0);
                    app.target_bands
                        .resize(app.theme.overlay.bar_count as usize, 0.0);
                    app.config = cfg;
                }
            }
        }
        Message::IpcDisconnected => {
            // Stay running; the subscription will reconnect.
        }
        _ => {} // layer-shell messages we don't handle
    }
    Task::none()
}

fn view(app: &App) -> Element<'_, Message> {
    let canvas: Element<Message> = Canvas::new(SpectrumProgram {
        state: app.state.clone(),
        bands: app.bands.clone(),
        anim_phase: app.anim_phase,
        theme: app.theme.clone(),
        style: app.config.overlay.style,
        anchor: app.config.overlay.anchor,
        opacity: app.config.overlay.opacity,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into();

    container(canvas)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn style(_app: &App, _theme: &IcedTheme) -> iced::theme::Style {
    // Fully transparent shell — we paint everything ourselves on the canvas.
    iced::theme::Style {
        background_color: Color::TRANSPARENT,
        text_color: Color::WHITE,
    }
}

fn subscription(_app: &App) -> iced::Subscription<Message> {
    use iced::Subscription;
    use std::time::Duration;

    let ipc = Subscription::run(ipc_subscription);
    let anim = iced::time::every(Duration::from_millis(16)).map(|_| Message::AnimTick);

    Subscription::batch(vec![ipc, anim])
}

fn ipc_subscription() -> impl futures::Stream<Item = Message> {
    iced::stream::channel(64, async |mut sender| {
        use futures::SinkExt;
        use tokio::io::{AsyncBufReadExt, BufReader};
        use tokio::net::UnixStream;

        let socket = ipc_socket_path();
        loop {
            if let Ok(stream) = UnixStream::connect(&socket).await {
                tracing::info!("Connected to murmurd at {}", socket.display());
                let mut lines = BufReader::new(stream).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(event) = serde_json::from_str::<IpcEvent>(&line) {
                        let _ = sender.send(Message::Ipc(event)).await;
                    }
                }
                let _ = sender.send(Message::IpcDisconnected).await;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    })
}

fn ipc_socket_path() -> std::path::PathBuf {
    murmur_core::config::load_or_default()
        .map(|cfg| cfg.ipc.socket_path)
        .unwrap_or_else(|_| murmur_core::config::IpcConfig::default().socket_path)
}

/// Linearly resample a band vector to a target length.
fn resample_bands(src: &[f32], target: usize) -> Vec<f32> {
    if src.is_empty() || target == 0 {
        return vec![0.0; target];
    }
    if src.len() == target {
        return src.to_vec();
    }
    let mut out = Vec::with_capacity(target);
    for i in 0..target {
        let pos = i as f32 * (src.len() - 1) as f32 / (target.saturating_sub(1).max(1) as f32);
        let lo = pos.floor() as usize;
        let hi = (lo + 1).min(src.len() - 1);
        let t = pos - lo as f32;
        out.push(src[lo] * (1.0 - t) + src[hi] * t);
    }
    out
}

pub fn run(config: Config) -> iced_layershell::Result {
    let margin = config.overlay.margin;
    let vertical_anchor = match config.overlay.anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::TopCenter | OverlayAnchor::TopRight => Anchor::Top,
        OverlayAnchor::BottomLeft | OverlayAnchor::BottomCenter | OverlayAnchor::BottomRight => {
            Anchor::Bottom
        }
        OverlayAnchor::Center => Anchor::empty(),
    };

    // Anchor to Bottom + Left + Right, full-width strip with the bubble
    // drawn centered inside. This is the most compatible anchoring across
    // wlroots compositors.
    iced_layershell::build_pattern::application(
        move || (App::new(config.clone()), Task::none()),
        namespace,
        update,
        view,
    )
    .style(style)
    .subscription(subscription)
    .settings(Settings {
        layer_settings: LayerShellSettings {
            size: Some((0, HEIGHT)),
            anchor: vertical_anchor | Anchor::Left | Anchor::Right,
            margin: (
                margin.top.max(0),
                margin.right.max(0),
                margin.bottom.max(0),
                margin.left.max(0),
            ),
            keyboard_interactivity: KeyboardInteractivity::None,
            layer: Layer::Overlay,
            exclusive_zone: -1,
            start_mode: StartMode::Active,
            ..Default::default()
        },
        antialiasing: true,
        ..Default::default()
    })
    .run()
}
