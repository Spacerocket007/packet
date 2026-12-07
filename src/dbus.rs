use std::sync::{Arc, LazyLock};

use tokio::sync::{
    Mutex,
    mpsc::{Receiver, Sender, channel},
};
use zbus::{Connection, object_server::InterfaceRef};

use crate::config::{DBUS_API_NAME, DBUS_API_PATH};

/// Something the panel applet asked the app to do.
#[derive(Debug, Clone)]
pub enum ApiCommand {
    ShowWindow,
    SendFiles(String),
    SendText(String),
    /// The applet's popup opened (true) or closed (false): look for devices
    /// only while someone can see them.
    Search(bool),
    Cancel(String),
    /// Send these files to the device with this id, without the window.
    SendPaths(String, Vec<String>),
    /// Accept (true) or decline the incoming request with this id.
    Respond(String, bool),
    /// Quit the app (from the applet's menu).
    Quit,
    /// Run the one-time direct Wi-Fi setup (asks for the password).
    RunSetup,
}

/// An incoming request as the applet shows it: (id, from, what, code,
/// status: "waiting" | "receiving" | "done" | "failed", progress 0..1).
pub type Incoming = (String, String, String, String, String, f64);

#[derive(Debug)]
pub struct Packet {
    pub device_name: String,
    pub visibility: bool,
    visibility_tx: Arc<Mutex<Sender<bool>>>,
    pub visibility_rx: Arc<Mutex<Receiver<bool>>>,
    /// Devices found nearby: (id, name).
    pub nearby: Vec<(String, String)>,
    /// Sends in progress or just done: (id, what's happening, progress 0..1,
    /// finished).
    pub transfers: Vec<(String, String, f64, bool)>,
    pub incoming: Vec<Incoming>,
    /// The direct Wi-Fi helper is missing or outdated.
    pub setup_needed: bool,
    /// Its setup is running right now.
    pub setup_running: bool,
    command_tx: Sender<ApiCommand>,
    pub command_rx: Arc<Mutex<Receiver<ApiCommand>>>,
}

#[zbus::interface(name = "io.github.spacerocket007.Packet1")]
impl Packet {
    #[zbus(property)]
    pub async fn device_name(&self) -> &str {
        &self.device_name
    }

    #[zbus(property)]
    pub async fn device_visibility(&self) -> bool {
        self.visibility
    }

    /// Also sends the param to the channel associated with `visibility_tx`.
    #[zbus(property)]
    pub async fn set_device_visibility(&mut self, visibility: bool) {
        self.visibility = visibility;
        _ = self
            .visibility_tx
            .lock()
            .await
            .send(visibility)
            .await
            .inspect_err(|err| tracing::warn!(%err));
    }

    #[zbus(property)]
    pub async fn nearby(&self) -> Vec<(String, String)> {
        self.nearby.clone()
    }

    #[zbus(property)]
    pub async fn transfers(&self) -> Vec<(String, String, f64, bool)> {
        self.transfers.clone()
    }

    /// Everything the applet shows, in one call: device name, visibility,
    /// nearby devices, sends.
    pub async fn state(
        &self,
    ) -> (
        String,
        bool,
        Vec<(String, String)>,
        Vec<(String, String, f64, bool)>,
        Vec<Incoming>,
    ) {
        (
            self.device_name.clone(),
            self.visibility,
            self.nearby.clone(),
            self.transfers.clone(),
            self.incoming.clone(),
        )
    }

    /// Whether direct Wi-Fi needs its one-time setup, and whether that
    /// setup is running.
    pub async fn setup_status(&self) -> (bool, bool) {
        (self.setup_needed, self.setup_running)
    }

    pub async fn run_setup(&self) {
        self.command(ApiCommand::RunSetup).await;
    }

    pub async fn respond(&self, id: String, accept: bool) {
        self.command(ApiCommand::Respond(id, accept)).await;
    }

    pub async fn quit(&self) {
        self.command(ApiCommand::Quit).await;
    }

    pub async fn set_visible(&mut self, visibility: bool) {
        self.set_device_visibility(visibility).await;
    }

    pub async fn show_window(&self) {
        self.command(ApiCommand::ShowWindow).await;
    }

    pub async fn send_files(&self, id: String) {
        self.command(ApiCommand::SendFiles(id)).await;
    }

    pub async fn send_paths(&self, id: String, paths: Vec<String>) {
        self.command(ApiCommand::SendPaths(id, paths)).await;
    }

    pub async fn send_text(&self, id: String) {
        self.command(ApiCommand::SendText(id)).await;
    }

    pub async fn search(&self, on: bool) {
        self.command(ApiCommand::Search(on)).await;
    }

    pub async fn cancel(&self, id: String) {
        self.command(ApiCommand::Cancel(id)).await;
    }
}

impl Packet {
    async fn command(&self, cmd: ApiCommand) {
        _ = self
            .command_tx
            .send(cmd)
            .await
            .inspect_err(|err| tracing::warn!(%err));
    }
}

static CONNECTION: LazyLock<Mutex<Option<Connection>>> = LazyLock::new(|| Mutex::new(None));

pub async fn get_connection() -> Option<Connection> {
    CONNECTION.lock().await.as_ref().cloned()
}

pub async fn create_connection(
    device_name: String,
    visibility: bool,
) -> anyhow::Result<Connection> {
    let mut conn_guard = CONNECTION.lock().await;

    if let Some(conn) = conn_guard.as_ref() {
        Ok(conn.clone())
    } else {
        let (tx, rx) = channel::<bool>(1);
        let (command_tx, command_rx) = channel::<ApiCommand>(8);
        let conn = zbus::connection::Builder::session()?
            .name(DBUS_API_NAME)?
            .serve_at(
                DBUS_API_PATH,
                Packet {
                    device_name,
                    visibility,
                    visibility_tx: Arc::new(Mutex::new(tx)),
                    visibility_rx: Arc::new(Mutex::new(rx)),
                    nearby: Vec::new(),
                    transfers: Vec::new(),
                    incoming: Vec::new(),
                    setup_needed: false,
                    setup_running: false,
                    command_tx,
                    command_rx: Arc::new(Mutex::new(command_rx)),
                },
            )?
            .build()
            .await?;
        *conn_guard = Some(conn.clone());

        Ok(conn)
    }
}

/// # Panics
/// Panics if `CONNECTION` is `None`.
pub async fn packet_iface() -> InterfaceRef<Packet> {
    get_connection()
        .await
        .expect("Session should be created before getting iface")
        .object_server()
        .interface::<_, Packet>(DBUS_API_PATH)
        .await
        .expect("Interface should be on the object path")
}
