use gettextrs::gettext;

use crate::config::APP_ID;

#[derive(Debug)]
pub struct Tray {
    pub tx: tokio::sync::mpsc::Sender<TrayMessage>,
    /// Devices found nearby: (endpoint ID, name).
    pub devices: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub enum TrayMessage {
    OpenWindow,
    /// The small Quick Send window (left click on the icon).
    QuickSend,
    SendFiles(String),
    SendText(String),
    Quit,
}

impl ksni::Tray for Tray {
    // Left click opens Quick Send, right click the menu.
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        APP_ID.into()
    }
    fn icon_name(&self) -> String {
        format!("{APP_ID}-symbolic")
    }
    fn title(&self) -> String {
        gettext("Packet")
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        _ = self.tx.try_send(TrayMessage::QuickSend);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: gettext("Quick Send…"),
                activate: Box::new(move |this: &mut Self| {
                    _ = this.tx.try_send(TrayMessage::QuickSend);
                }),
                ..Default::default()
            }
            .into(),
        ];

        if !self.devices.is_empty() {
            items.push(ksni::MenuItem::Separator);
            for (id, name) in &self.devices {
                let files_id = id.clone();
                let text_id = id.clone();
                items.push(
                    SubMenu {
                        label: name.clone(),
                        submenu: vec![
                            StandardItem {
                                label: gettext("Send Files…"),
                                activate: Box::new(move |this: &mut Self| {
                                    _ = this
                                        .tx
                                        .try_send(TrayMessage::SendFiles(files_id.clone()));
                                }),
                                ..Default::default()
                            }
                            .into(),
                            StandardItem {
                                label: gettext("Send Text…"),
                                activate: Box::new(move |this: &mut Self| {
                                    _ = this.tx.try_send(TrayMessage::SendText(text_id.clone()));
                                }),
                                ..Default::default()
                            }
                            .into(),
                        ],
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: gettext("Open Packet"),
                activate: Box::new(move |this: &mut Self| {
                    _ = this.tx.try_send(TrayMessage::OpenWindow);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: gettext("Exit"),
                icon_name: "application-exit-symbolic".into(),
                activate: Box::new(move |this: &mut Self| {
                    _ = this.tx.try_send(TrayMessage::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}
