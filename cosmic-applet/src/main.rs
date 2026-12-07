//! Packet in the COSMIC panel: a dropdown with the devices nearby and what
//! is being sent. The Packet app does the work; this only shows it.

mod packet;

use std::time::Duration;

use cosmic::app::{Core, Task};
use cosmic::iced::platform_specific::shell::commands::popup::{destroy_popup, get_popup};
use cosmic::iced::window::Id;
use cosmic::iced::{Alignment, Length, Limits, Subscription};
use cosmic::widget;
use cosmic::{Application, Element};

use packet::Snapshot;

const APP_ID: &str = "io.github.spacerocket007.Packet.CosmicApplet";
const ICON: &str = "io.github.spacerocket007.Packet.CosmicApplet-symbolic";
/// The same icon with a dot: someone wants to send something.
const ICON_ATTENTION: &str = "io.github.spacerocket007.Packet.CosmicApplet-attention-symbolic";

fn main() -> cosmic::iced::Result {
    cosmic::applet::run::<PacketApplet>(())
}

#[derive(Default)]
struct PacketApplet {
    core: Core,
    popup: Option<Id>,
    /// Files waiting for a device to be picked (none come in yet: COSMIC's
    /// panel doesn't pass drags on to applets).
    pending: Vec<String>,
    state: Snapshot,
    /// Per send: (last progress, when, bytes-fraction per second), to say
    /// how long is left, like the app does.
    speed: std::collections::HashMap<String, (f64, std::time::Instant, f64)>,
}

/// "About 4 s left", from the fraction still to go and the rate.
fn time_left(rest: f64, rate: f64) -> Option<String> {
    if rate <= 0.0 {
        return None;
    }
    let secs = (rest / rate).ceil() as u64;
    Some(if secs < 60 {
        format!("About {} s left", secs.max(1))
    } else {
        format!("About {} min {} s left", secs / 60, secs % 60)
    })
}

#[derive(Debug, Clone)]
enum Message {
    TogglePopup,
    PopupClosed(Id),
    Tick,
    State(Snapshot),
    SetVisible(bool),
    SendFiles(String),
    SendText(String),
    Cancel(String),
    OpenPacket,
    Respond(String, bool),
    RunSetup,
    SendPending(String),
    ClearPending,
    Quit,
    Done,
}

type Column<'a> = cosmic::iced::widget::Column<'a, Message, cosmic::Theme, cosmic::Renderer>;
type Row<'a> = cosmic::iced::widget::Row<'a, Message, cosmic::Theme, cosmic::Renderer>;

fn col<'a>() -> Column<'a> {
    widget::column(Vec::<Element<'a, Message>>::new())
}

fn row<'a>() -> Row<'a> {
    widget::row(Vec::<Element<'a, Message>>::new())
}

/// Runs a call to Packet in the background, then refreshes.
fn run<F>(f: F) -> Task<Message>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    cosmic::task::future(async move {
        f.await;
        Message::Done
    })
}

impl Application for PacketApplet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        let app = PacketApplet {
            core,
            ..Default::default()
        };
        (
            app,
            Task::batch([
                cosmic::task::message(Message::Tick),
                run(packet::ensure_running()),
            ]),
        )
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        // Quicker while the dropdown is open (progress), slow otherwise.
        let every = if self.popup.is_some() || self.panel_label().is_some() {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(2)
        };
        cosmic::iced::time::every(every).map(|_| Message::Tick)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::TogglePopup => {
                if let Some(id) = self.popup.take() {
                    return Task::batch([destroy_popup(id), run(packet::search(false))]);
                }
                return self.open_popup();
            }
            Message::SendPending(id) => {
                let paths = std::mem::take(&mut self.pending);
                return self.close_then(packet::send_paths(id, paths));
            }
            Message::ClearPending => self.pending.clear(),
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    return run(packet::search(false));
                }
            }
            Message::Tick | Message::Done => {
                return cosmic::task::future(async { Message::State(packet::snapshot().await) });
            }
            Message::State(state) => {
                let now = std::time::Instant::now();
                for (id, _, progress, finished) in &state.transfers {
                    if *finished || *progress <= 0.0 {
                        self.speed.remove(id);
                        continue;
                    }
                    let entry = self.speed.entry(id.clone()).or_insert((*progress, now, 0.0));
                    let dt = now.duration_since(entry.1).as_secs_f64();
                    if dt >= 0.3 && *progress > entry.0 {
                        let rate = (*progress - entry.0) / dt;
                        // Smooth it so the time doesn't jump around.
                        entry.2 = if entry.2 > 0.0 { entry.2 * 0.6 + rate * 0.4 } else { rate };
                        entry.0 = *progress;
                        entry.1 = now;
                    }
                }
                for (id, .., status, progress) in &state.incoming {
                    let key = format!("in:{id}");
                    if !status.starts_with("receiving") || *progress <= 0.0 {
                        self.speed.remove(&key);
                        continue;
                    }
                    let entry = self.speed.entry(key).or_insert((*progress, now, 0.0));
                    let dt = now.duration_since(entry.1).as_secs_f64();
                    if dt >= 0.3 && *progress > entry.0 {
                        let rate = (*progress - entry.0) / dt;
                        entry.2 = if entry.2 > 0.0 { entry.2 * 0.6 + rate * 0.4 } else { rate };
                        entry.0 = *progress;
                        entry.1 = now;
                    }
                }
                self.state = state;
            }
            Message::SetVisible(on) => {
                self.state.visible = on;
                return run(packet::set_visible(on));
            }
            Message::SendFiles(id) => return self.close_then(packet::send_files(id)),
            Message::SendText(id) => return self.close_then(packet::send_text(id)),
            Message::Cancel(id) => return run(packet::cancel(id)),
            Message::OpenPacket => return self.close_then(packet::show_window()),
            Message::Respond(id, accept) => return run(packet::respond(id, accept)),
            Message::RunSetup => return run(packet::run_setup()),
            Message::Quit => return self.close_then(packet::quit()),
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let waiting = self
            .state
            .incoming
            .iter()
            .any(|(.., status, _)| status == "waiting");
        let icon = if waiting { ICON_ATTENTION } else { ICON };

        // While something is going on, say it right in the panel, so the
        // dropdown doesn't have to be open.
        let Some(label) = self.panel_label() else {
            let button = self.core.applet.icon_button(icon).on_press(Message::TogglePopup);
            return button.into();
        };
        let size = self.core.applet.suggested_size(true).0;
        let content = row()
            .spacing(6)
            .align_y(Alignment::Center)
            .push(widget::icon::from_name(icon).size(size))
            .push(self.core.applet.text(label));
        let button = widget::button::custom(content)
            .class(cosmic::theme::Button::AppletIcon)
            .padding([4, 10])
            .on_press(Message::TogglePopup);
        button.into()
    }

    fn view_window(&self, _id: Id) -> Element<'_, Message> {
        let mut content = col().spacing(14).padding(16);

        if self.state.outdated || !self.state.running {
            let text = if self.state.outdated {
                "The running Packet is an older version. Update it to use it from the panel."
            } else {
                "Packet isn't running."
            };
            content = content
                .push(header(None, "Packet", "Send files to devices nearby"))
                .push(card(widget::text::body(text).into()))
                .push(
                    widget::button::suggested("Start Packet")
                        .on_press(Message::OpenPacket)
                        .width(Length::Fill),
                );
            return self.core.applet.popup_container(content).into();
        }

        // Header: who we are, and whether others can see us.
        let subtitle = if self.state.visible {
            format!("Visible as “{}”", self.state.device_name)
        } else {
            "Hidden from others".to_string()
        };
        content = content.push(header(
            Some(widget::toggler(self.state.visible).on_toggle(Message::SetVisible).into()),
            "Packet",
            &subtitle,
        ));

        // Direct Wi-Fi isn't set up (first start, or the helper changed in
        // an update): files would only come over Bluetooth.
        if self.state.setup_needed {
            let button = if self.state.setup_running {
                widget::button::suggested("Waiting for password…")
            } else {
                widget::button::suggested("Set Up").on_press(Message::RunSetup)
            };
            content = content.push(card(
                col()
                    .spacing(10)
                    .push(
                        row()
                            .spacing(12)
                            .align_y(Alignment::Center)
                            .push(widget::icon::from_name("network-wireless-symbolic").size(24))
                            .push(
                                col()
                                    .spacing(2)
                                    .width(Length::Fill)
                                    .push(widget::text::heading("Direct Wi-Fi needs setup"))
                                    .push(widget::text::caption(
                                        "One time, with your password. Until then, files come over Bluetooth (slow).",
                                    )),
                            ),
                    )
                    .push(button.width(Length::Fill))
                    .into(),
            ));
        }

        // Someone sending to us.
        for incoming in &self.state.incoming {
            let left = self
                .speed
                .get(&format!("in:{}", incoming.0))
                .and_then(|(_, _, rate)| time_left(1.0 - incoming.5, *rate));
            content = content.push(incoming_card(incoming, left));
        }

        // Files dropped on the panel icon, waiting for a device.
        if !self.pending.is_empty() {
            let n = self.pending.len();
            content = content.push(card(
                row()
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .push(widget::icon::from_name("document-send-symbolic").size(24))
                    .push(
                        widget::text::body(if n == 1 {
                            "1 file ready. Pick a device below.".to_string()
                        } else {
                            format!("{n} files ready. Pick a device below.")
                        })
                        .width(Length::Fill),
                    )
                    .push(
                        widget::button::icon(widget::icon::from_name("window-close-symbolic"))
                            .on_press(Message::ClearPending),
                    )
                    .into(),
            ));
        }

        // Nearby devices.
        let searching = if self.state.nearby.is_empty() {
            "Looking…"
        } else {
            ""
        };
        content = content.push(
            row()
                .align_y(Alignment::Center)
                .push(widget::text::heading("Nearby").width(Length::Fill))
                .push(widget::text::caption(searching)),
        );
        if self.state.nearby.is_empty() {
            content = content.push(card(
                row()
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .push(widget::icon::from_name("phone-symbolic").size(32))
                    .push(
                        col()
                            .spacing(2)
                            .push(widget::text::body("Nothing nearby yet"))
                            .push(widget::text::caption(
                                "Unlock the phone and set Quick Share to Everyone. No pairing needed.",
                            )),
                    )
                    .into(),
            ));
        }
        for (id, name) in &self.state.nearby {
            content = content.push(self.device_card(id, name));
        }

        // Footer.
        content = content.push(
            row()
                .spacing(8)
                .push(
                    widget::button::standard("Open Packet")
                        .leading_icon(widget::icon::from_name("window-new-symbolic"))
                        .on_press(Message::OpenPacket)
                        .width(Length::Fill),
                )
                .push(
                    widget::button::standard("Quit")
                        .leading_icon(widget::icon::from_name("system-shutdown-symbolic"))
                        .on_press(Message::Quit),
                ),
        );

        self.core.applet.popup_container(content).into()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

impl PacketApplet {
    fn open_popup(&mut self) -> Task<Message> {
        let Some(main_id) = self.core.main_window_id() else {
            return Task::none();
        };
        let new_id = Id::unique();
        self.popup = Some(new_id);
        let mut settings = self
            .core
            .applet
            .get_popup_settings(main_id, new_id, None, None, None);
        settings.positioner.size_limits = Limits::NONE
            .min_width(320.0)
            .max_width(380.0)
            .min_height(120.0)
            .max_height(640.0);
        Task::batch([get_popup(settings), run(packet::search(true))])
    }

    /// A few words for the panel while a request or a send is going on.
    fn panel_label(&self) -> Option<String> {
        for (_, _, _, _, status, progress) in &self.state.incoming {
            match status.as_str() {
                "waiting" => return Some("Accept?".to_string()),
                s if s.starts_with("receiving") => {
                    let link = s.split_once('|').map_or("", |(_, l)| l);
                    return Some(if is_setup(link) {
                        "Wi-Fi…".to_string()
                    } else {
                        format!("{}%", (progress * 100.0) as u32)
                    });
                }
                "connecting" => return Some("Connecting…".to_string()),
                _ => {}
            }
        }
        for (_, text, progress, finished) in &self.state.transfers {
            if *finished {
                continue;
            }
            return Some(if let Some(code) = text.strip_prefix("Accept on the other device · code ") {
                format!("Code {code}")
            } else if text.starts_with("Setting up") || text.starts_with("Connecting to the phone") {
                "Wi-Fi…".to_string()
            } else if text.starts_with("Sending") {
                format!("{}%", (progress * 100.0) as u32)
            } else {
                "Connecting…".to_string()
            });
        }
        None
    }

    /// Closes the dropdown (the file chooser or window opens next), then
    /// runs the call.
    fn close_then<F>(&mut self, f: F) -> Task<Message>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let close = match self.popup.take() {
            Some(id) => destroy_popup(id),
            None => Task::none(),
        };
        Task::batch([close, run(f)])
    }

    fn device_card<'a>(&'a self, id: &'a str, name: &'a str) -> Element<'a, Message> {
        let transfer = self.state.transfers.iter().find(|(t, ..)| t == id);
        let busy = transfer.is_some_and(|(_, _, _, finished)| !finished);

        // The same words as the app: what the connection is doing, then the
        // time left and how the file is going out.
        let mut code: Option<&str> = None;
        let status: String = match transfer {
            Some((_, text, progress, false)) => {
                if let Some(c) = text.strip_prefix("Accept on the other device · code ") {
                    code = Some(c);
                    "Accept on the other device".to_string()
                } else if text.starts_with("Sending over direct Wi-Fi") {
                    let left = self
                        .speed
                        .get(id)
                        .and_then(|(_, _, rate)| time_left(1.0 - progress, *rate));
                    // "Sending over direct Wi-Fi, 5 GHz…" from newer Packet builds.
                    let via = match text.split_once(", ") {
                        Some((_, band)) => format!("Direct Wi-Fi, {}", band.trim_end_matches('…')),
                        None => "Direct Wi-Fi".to_string(),
                    };
                    match left {
                        Some(left) => format!("{left} · {via}"),
                        None => via,
                    }
                } else if text.starts_with("Sending over Bluetooth") {
                    "Over Bluetooth, this is slow".to_string()
                } else {
                    text.clone()
                }
            }
            Some((_, text, _, true)) => text.clone(),
            None => "Ready to receive".to_string(),
        };
        let mut top = row()
            .spacing(12)
            .align_y(Alignment::Center)
            .push(avatar(name))
            .push(
                col()
                    .spacing(2)
                    .width(Length::Fill)
                    .push(widget::text::heading(name))
                    .push(widget::text::caption(status)),
            );
        if busy {
            top = top.push(
                widget::button::icon(widget::icon::from_name("window-close-symbolic"))
                    .on_press(Message::Cancel(id.to_string())),
            );
        }

        let mut inner = col().spacing(10).push(top);
        if let Some(code) = code {
            inner = inner.push(
                row()
                    .align_y(Alignment::Center)
                    .push(widget::text::caption("Check the code matches").width(Length::Fill))
                    .push(widget::text::title3(code)),
            );
        }
        if busy {
            if let Some((_, _, progress, _)) = transfer {
                inner = inner.push(cosmic::iced::widget::progress_bar(
                    0.0..=1.0,
                    *progress as f32,
                ));
            }
        } else if !self.pending.is_empty() {
            inner = inner.push(
                widget::button::suggested("Send")
                    .leading_icon(widget::icon::from_name("document-send-symbolic"))
                    .on_press(Message::SendPending(id.to_string()))
                    .width(Length::Fill),
            );
        } else {
            inner = inner.push(
                row()
                    .spacing(8)
                    .push(
                        widget::button::suggested("Files")
                            .leading_icon(widget::icon::from_name("document-send-symbolic"))
                            .on_press(Message::SendFiles(id.to_string()))
                            .width(Length::Fill),
                    )
                    .push(
                        widget::button::standard("Text")
                            .leading_icon(widget::icon::from_name("insert-text-symbolic"))
                            .on_press(Message::SendText(id.to_string()))
                            .width(Length::Fill),
                    ),
            );
        }
        card(inner.into())
    }
}

/// The top of the dropdown: app icon, title and subtitle, and an optional
/// control on the right.
fn header<'a>(control: Option<Element<'a, Message>>, title: &'a str, subtitle: &str) -> Element<'a, Message> {
    let icon = widget::container(widget::icon::from_name(ICON).size(24))
        .padding(10)
        .class(cosmic::theme::Container::custom(|theme| {
            let accent: cosmic::iced::Color = theme.cosmic().accent_color().into();
            cosmic::iced::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(accent.scale_alpha(0.18))),
                icon_color: Some(accent),
                border: cosmic::iced::Border {
                    radius: 12.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        }));
    let mut r = row()
        .spacing(12)
        .align_y(Alignment::Center)
        .push(icon)
        .push(
            col()
                .width(Length::Fill)
                .push(widget::text::title3(title))
                .push(widget::text::caption(subtitle.to_string())),
        );
    if let Some(control) = control {
        r = r.push(control);
    }
    r.into()
}

/// A rounded card, like the sections of COSMIC's own applets.
fn card(content: Element<'_, Message>) -> Element<'_, Message> {
    widget::container(content)
        .padding(14)
        .width(Length::Fill)
        .class(cosmic::theme::Container::Card)
        .into()
}

/// A round badge with the device's initials, in the accent colour.
fn avatar(name: &str) -> Element<'static, Message> {
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .collect::<String>()
        .to_uppercase();
    widget::container(widget::text::heading(initials))
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(40.0))
        .center_x(Length::Fixed(40.0))
        .center_y(Length::Fixed(40.0))
        .class(cosmic::theme::Container::custom(|theme| {
            let accent: cosmic::iced::Color = theme.cosmic().accent_color().into();
            cosmic::iced::widget::container::Style {
                background: Some(cosmic::iced::Background::Color(accent)),
                text_color: Some(cosmic::iced::Color::WHITE),
                border: cosmic::iced::Border {
                    radius: 20.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        }))
        .into()
}

/// A request coming in: who, what, the code to compare, and Accept/Decline.
fn incoming_card<'a>(
    incoming: &'a packet::Incoming,
    left: Option<String>,
) -> Element<'a, Message> {
    let (id, from, what, code, status, progress) = incoming;
    // "receiving|<what the connection is doing>", from newer Packet builds.
    let (kind, link) = status.split_once('|').unwrap_or((status.as_str(), ""));
    let setting_up = is_setup(link);
    let caption = match kind {
        "connecting" => "is connecting…".to_string(),
        "waiting" => format!("wants to send you {what}"),
        "receiving" if setting_up => link.to_string(),
        "receiving" => match (left, link.is_empty()) {
            (Some(left), false) => format!("{left} · {link}"),
            (Some(left), true) => left,
            (None, false) => link.to_string(),
            (None, true) => format!("Receiving {what}…"),
        },
        "done" => format!("Received {what} · in Downloads"),
        _ => "Didn’t go through".to_string(),
    };
    let status = kind;
    let mut inner = col().spacing(10).push(
        row()
            .spacing(12)
            .align_y(Alignment::Center)
            .push(avatar(from))
            .push(
                col()
                    .spacing(2)
                    .width(Length::Fill)
                    .push(widget::text::heading(from.as_str()))
                    .push(widget::text::caption(caption)),
            ),
    );
    match status {
        "waiting" => {
            if !code.is_empty() {
                inner = inner.push(
                    row()
                        .align_y(Alignment::Center)
                        .push(widget::text::caption("Check the code matches").width(Length::Fill))
                        .push(widget::text::title3(code.as_str())),
                );
            }
            inner = inner.push(
                row()
                    .spacing(8)
                    .push(
                        widget::button::standard("Decline")
                            .on_press(Message::Respond(id.clone(), false))
                            .width(Length::Fill),
                    )
                    .push(
                        widget::button::suggested("Accept")
                            .on_press(Message::Respond(id.clone(), true))
                            .width(Length::Fill),
                    ),
            );
        }
        "receiving" if !setting_up => {
            inner = inner.push(cosmic::iced::widget::progress_bar(0.0..=1.0, *progress as f32));
        }
        _ => {}
    }
    card(inner.into())
}

/// The connection is still being set up (nothing to time yet).
fn is_setup(link: &str) -> bool {
    link.starts_with("Setting up") || link.starts_with("Waiting for") || link.starts_with("Phone joined")
}

