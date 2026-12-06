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
            Duration::from_secs(5)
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
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        self.core
            .applet
            .icon_button(ICON)
            .on_press(Message::TogglePopup)
            .into()
    }

    fn view_window(&self, _id: Id) -> Element<'_, Message> {
        let mut content = col().spacing(12).padding(16);

        if self.state.outdated {
            content = content
                .push(widget::text::title4("Packet"))
                .push(widget::text::body(
                    "The running Packet is an older version. Update it (or start the new build) to use it from the panel.",
                ))
                .push(widget::button::standard("Open Packet").on_press(Message::OpenPacket));
            return self.core.applet.popup_container(content).into();
        }

        if !self.state.running {
            content = content
                .push(widget::text::title4("Packet"))
                .push(widget::text::body("Packet isn't running."))
                .push(widget::button::suggested("Start Packet").on_press(Message::OpenPacket));
            return self.core.applet.popup_container(content).into();
        }

        // Header: who we are, and whether others can see us.
        let header = row()
            .spacing(12)
            .align_y(Alignment::Center)
            .push(
                col()
                    .width(Length::Fill)
                    .push(widget::text::title4("Packet"))
                    .push(widget::text::caption(format!(
                        "Visible as “{}”",
                        self.state.device_name
                    ))),
            )
            .push(widget::toggler(self.state.visible).on_toggle(Message::SetVisible));
        content = content.push(header).push(widget::divider::horizontal::default());

        content = content.push(widget::text::heading("Nearby"));
        if self.state.nearby.is_empty() {
            content = content.push(widget::text::body(
                "Looking for devices… Unlock the phone and set Quick Share to Everyone. No pairing needed.",
            ));
        }
        for (id, name) in &self.state.nearby {
            content = content.push(self.device_card(id, name));
        }

        content = content
            .push(widget::divider::horizontal::default())
            .push(
                widget::container(
                    widget::button::text("Open Packet").on_press(Message::OpenPacket),
                )
                .width(Length::Fill)
                .align_x(cosmic::iced::alignment::Horizontal::Right),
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

        let mut top = row()
            .spacing(10)
            .align_y(Alignment::Center)
            .push(widget::icon::from_name("phone-symbolic").size(24))
            .push(widget::text::heading(name).width(Length::Fill));

        let busy = transfer.is_some_and(|(_, _, _, finished)| !finished);
        if busy {
            top = top.push(widget::button::text("Cancel").on_press(Message::Cancel(id.to_string())));
        } else {
            top = top
                .push(widget::button::suggested("Files").on_press(Message::SendFiles(id.to_string())))
                .push(widget::button::standard("Text").on_press(Message::SendText(id.to_string())));
        }

        let mut card = col().spacing(8).push(top);
        if let Some((_, text, progress, finished)) = transfer {
            card = card.push(widget::text::caption(text.as_str()));
            if !finished && *progress > 0.0 {
                card = card.push(cosmic::iced::widget::progress_bar(
                    0.0..=1.0,
                    *progress as f32,
                ));
            }
        }

        widget::container(card)
            .padding(12)
            .width(Length::Fill)
            .class(cosmic::theme::Container::Card)
            .into()
    }
}
