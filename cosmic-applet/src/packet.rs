//! Talks to the running Packet app over D-Bus. Packet does the sending; the
//! applet only shows what Packet reports and passes on what the user picks.

use tokio::sync::OnceCell;
use zbus::Connection;

/// Where Packet answers: the release build first, then a development build.
const TARGETS: [(&str, &str); 2] = [
    ("io.github.spacerocket007.Packet.Api", "/io/github/spacerocket007/Packet"),
    (
        "io.github.spacerocket007.Packet.Devel.Api",
        "/io/github/spacerocket007/Packet/Devel",
    ),
];
const INTERFACE: &str = "io.github.spacerocket007.Packet1";

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Packet is running and answered.
    pub running: bool,
    /// Packet runs but is a version without the applet connection.
    pub outdated: bool,
    pub device_name: String,
    pub visible: bool,
    /// (id, name)
    pub nearby: Vec<(String, String)>,
    /// (id, what's happening, progress 0..1, finished)
    pub transfers: Vec<(String, String, f64, bool)>,
    /// (id, from, what, code, status: waiting | receiving | done | failed,
    /// progress 0..1)
    pub incoming: Vec<Incoming>,
    /// Direct Wi-Fi needs its one-time setup.
    pub setup_needed: bool,
    /// That setup is running (the system asks for the password).
    pub setup_running: bool,
}

pub type Incoming = (String, String, String, String, String, f64);

type State = (
    String,
    bool,
    Vec<(String, String)>,
    Vec<(String, String, f64, bool)>,
    Vec<Incoming>,
);

static CONNECTION: OnceCell<Connection> = OnceCell::const_new();

async fn connection() -> zbus::Result<&'static Connection> {
    CONNECTION.get_or_try_init(Connection::session).await
}

/// The first Packet that is running, if any.
async fn running_target() -> Option<(&'static str, &'static str)> {
    let conn = connection().await.ok()?;
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    for (name, path) in TARGETS {
        let Ok(bus_name) = zbus::names::BusName::try_from(name) else {
            continue;
        };
        if dbus.name_has_owner(bus_name).await.unwrap_or(false) {
            return Some((name, path));
        }
    }
    None
}

async fn proxy(name: &'static str, path: &'static str) -> zbus::Result<zbus::Proxy<'static>> {
    let conn = connection().await?;
    zbus::Proxy::new(conn, name, path, INTERFACE).await
}

pub async fn snapshot() -> Snapshot {
    let Some((name, path)) = running_target().await else {
        return Snapshot::default();
    };
    let Ok(p) = proxy(name, path).await else {
        return Snapshot::default();
    };
    match p.call::<_, _, State>("State", &()).await {
        Ok((device_name, visible, nearby, transfers, incoming)) => {
            // Older Packets don't have this: nothing to set up then.
            let (setup_needed, setup_running) = p
                .call::<_, _, (bool, bool)>("SetupStatus", &())
                .await
                .unwrap_or_default();
            Snapshot {
                running: true,
                outdated: false,
                device_name,
                visible,
                nearby,
                transfers,
                incoming,
                setup_needed,
                setup_running,
            }
        }
        Err(_) => Snapshot {
            outdated: true,
            ..Default::default()
        },
    }
}

/// Calls a method on the running Packet. When none runs, "ShowWindow"
/// starts it (D-Bus activation) and the rest are dropped.
async fn call<B>(method: &'static str, body: &B)
where
    B: serde::ser::Serialize + zbus::zvariant::DynamicType,
{
    let target = match running_target().await {
        Some(t) => t,
        None if method == "ShowWindow" => TARGETS[0],
        None => return,
    };
    if let Ok(p) = proxy(target.0, target.1).await {
        let result = p.call::<_, _, ()>(method, body).await;
        // No development build installed: try the release one.
        if result.is_err() && method == "ShowWindow" && target == TARGETS[0] {
            if let Ok(p) = proxy(TARGETS[1].0, TARGETS[1].1).await {
                let _ = p.call::<_, _, ()>(method, body).await;
            }
        }
    }
}

pub async fn show_window() {
    if let Some((name, path)) = running_target().await {
        if let Ok(p) = proxy(name, path).await {
            if p.call::<_, _, ()>("ShowWindow", &()).await.is_ok() {
                return;
            }
            // An older Packet without this call: bring it up the normal way.
        }
    }
    // Not running (or too old to answer): start the installed app, which
    // also brings an already running one to the front.
    for app in ["io.github.spacerocket007.Packet", "io.github.spacerocket007.Packet.Devel"] {
        if !installed(app).await {
            continue;
        }
        let _ = tokio::process::Command::new("flatpak")
            .args(["run", app])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        return;
    }
}

async fn installed(app: &str) -> bool {
    tokio::process::Command::new("flatpak")
        .args(["info", app])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success())
}

pub async fn send_files(id: String) {
    call("SendFiles", &(id,)).await;
}

pub async fn send_paths(id: String, paths: Vec<String>) {
    call("SendPaths", &(id, paths)).await;
}

/// The panel is where Packet lives on COSMIC: start it hidden when it
/// isn't running (it shows its window by itself on the very first start).
pub async fn ensure_running() {
    if running_target().await.is_some() {
        return;
    }
    for app in ["io.github.spacerocket007.Packet", "io.github.spacerocket007.Packet.Devel"] {
        if !installed(app).await {
            continue;
        }
        let _ = tokio::process::Command::new("flatpak")
            .args(["run", app, "--background"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        return;
    }
}

pub async fn send_text(id: String) {
    call("SendText", &(id,)).await;
}

pub async fn cancel(id: String) {
    call("Cancel", &(id,)).await;
}

pub async fn search(on: bool) {
    call("Search", &(on,)).await;
}

pub async fn set_visible(on: bool) {
    call("SetVisible", &(on,)).await;
}

pub async fn run_setup() {
    call("RunSetup", &()).await;
}

pub async fn respond(id: String, accept: bool) {
    call("Respond", &(id, accept)).await;
}

pub async fn quit() {
    call("Quit", &()).await;
}
