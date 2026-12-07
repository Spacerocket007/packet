//! One-time setup of the hotspot helper used for transfers without a shared
//! network (see build-aux/hotspot). The helper runs as root on the host, so
//! from inside Flatpak the setup is run on the host through flatpak-spawn.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow};

use crate::config;

const HELPER: &str = "/usr/local/libexec/packet-hotspot";
/// Bumped with every change to build-aux/hotspot/packet-hotspot, so an older
/// installed helper counts as not set up and the setup is offered again.
const HELPER_VERSION: u32 = 2;
const POLICY: &str = "/usr/share/polkit-1/actions/io.github.spacerocket007.Packet.hotspot.policy";

fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

fn host_command(args: &[&str]) -> Command {
    let mut c = if in_flatpak() {
        let mut c = Command::new("flatpak-spawn");
        c.arg("--host").arg(args[0]);
        c
    } else {
        Command::new(args[0])
    };
    c.args(&args[1..]);
    c
}

/// Whether the helper and what it needs are installed.
pub async fn is_ready() -> bool {
    crate::tokio_runtime()
        .spawn_blocking(|| {
            let script = format!(
                "test -x {HELPER} && grep -q 'helper-version: {HELPER_VERSION}' {HELPER} && test -f {POLICY} && command -v hostapd && command -v dnsmasq"
            );
            host_command(&["sh", "-c", &script])
                .output()
                .is_ok_and(|o| o.status.success())
        })
        .await
        .unwrap_or(false)
}

/// Installs the helper, asking for the administrator password.
pub async fn run() -> anyhow::Result<()> {
    crate::tokio_runtime()
        .spawn_blocking(|| -> anyhow::Result<()> {
            let src = PathBuf::from(config::PKGDATADIR).join("hotspot");
            // The host can't see the app's files: copy them to the app's
            // runtime folder, which has the same path on the host.
            let dir = if in_flatpak() {
                let runtime = std::env::var("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR")?;
                let app_id = std::env::var("FLATPAK_ID").unwrap_or_else(|_| config::APP_ID.into());
                let dir = PathBuf::from(runtime)
                    .join("app")
                    .join(app_id)
                    .join("hotspot-setup");
                std::fs::create_dir_all(&dir)?;
                for name in [
                    "packet-hotspot",
                    "setup-root.sh",
                    "io.github.spacerocket007.Packet.hotspot.policy",
                ] {
                    std::fs::copy(src.join(name), dir.join(name))
                        .with_context(|| format!("copying {name}"))?;
                }
                dir
            } else {
                src
            };
            let dir = dir.to_string_lossy().to_string();
            let script = format!("{dir}/setup-root.sh");
            let out = host_command(&["pkexec", "sh", &script, &dir]).output()?;
            if out.status.success() {
                Ok(())
            } else {
                Err(anyhow!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                ))
            }
        })
        .await?
}
