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

const APP_ID: &str = "io.github.nozwock.Packet.CosmicApplet";
const ICON: &str = "io.github.nozwock.Packet.CosmicApplet-symbolic";
/// The same icon with a dot: someone wants to send something.
const ICON_ATTENTION: &str = "io.github.nozwock.Packet.CosmicApplet-attention-symbolic";

fn main() -> cosmic::iced::Result {
    cosmic::applet::run::<PacketApplet>(())
}

#[derive(Default)]
struct PacketApplet {
    core: Core,
    popup: Option<Id>,
    state: Snapshot,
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
        (app, cosmic::task::message(Message::Tick))
    }

    fn on_close_requested(&self, id: Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        // Quicker while the dropdown is open (progress), slow otherwise.
        let every = if self.popup.is_some() {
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
                let Some(main_id) = self.core.main_window_id() else {
                    return Task::none();
                };
                let new_id = Id::unique();
                self.popup = Some(new_id);
                let mut settings =
                    self.core
                        .applet
                        .get_popup_settings(main_id, new_id, None, None, None);
                settings.positioner.size_limits = Limits::NONE
                    .min_width(320.0)
                    .max_width(380.0)
                    .min_height(120.0)
                    .max_height(640.0);
                return Task::batch([get_popup(settings), run(packet::search(true))]);
            }
            Message::PopupClosed(id) => {
                if self.popup == Some(id) {
                    self.popup = None;
                    return run(packet::search(false));
                }
            }
            Message::Tick | Message::Done => {
                return cosmic::task::future(async { Message::State(packet::snapshot().await) });
            }
            Message::State(state) => self.state = state,
            Message::SetVisible(on) => {
                self.state.visible = on;
                return run(packet::set_visible(on));
            }
            Message::SendFiles(id) => return self.close_then(packet::send_files(id)),
            Message::SendText(id) => return self.close_then(packet::send_text(id)),
            Message::Cancel(id) => return run(packet::cancel(id)),
            Message::OpenPacket => return self.close_then(packet::show_window()),
            Message::Respond(id, accept) => return run(packet::respond(id, accept)),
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
        self.core
            .applet
            .icon_button(if waiting { ICON_ATTENTION } else { ICON })
            .on_press(Message::TogglePopup)
            .into()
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

        // Someone sending to us.
        for incoming in &self.state.incoming {
            content = content.push(incoming_card(incoming));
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

        let status = match transfer {
            Some((_, text, _, _)) => text.as_str(),
            None => "Ready to receive",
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
        if busy {
            if let Some((_, _, progress, _)) = transfer {
                inner = inner.push(cosmic::iced::widget::progress_bar(
                    0.0..=1.0,
                    *progress as f32,
                ));
            }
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
fn incoming_card(incoming: &packet::Incoming) -> Element<'_, Message> {
    let (id, from, what, code, status, progress) = incoming;
    let caption = match status.as_str() {
        "waiting" => format!("wants to send you {what}"),
        "receiving" => format!("Receiving {what}…"),
        "done" => format!("Received {what} · in Downloads"),
        _ => "Didn’t go through".to_string(),
    };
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
    match status.as_str() {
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
        "receiving" => {
            inner = inner.push(cosmic::iced::widget::progress_bar(0.0..=1.0, *progress as f32));
        }
        _ => {}
    }
    card(inner.into())
}
