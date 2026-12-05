# <img src="data/icons/io.github.nozwock.Packet.svg" /> Packet

A partial implementation of Google's Quick Share protocol that lets you send and receive files wirelessly from Android devices using Quick Share, or another device with Packet.

<div align="center">
    <img src="data/resources/screenshots/packet-receive.png" alt="screenshot" />
</div>

## About this fork

**Quick Share that just works, like AirDrop.** Pick your laptop in Quick Share on your Android phone, check the PIN, hit Accept, done.

- **No pairing.** The phone and laptop never need to be paired over Bluetooth beforehand.
- **No shared Wi-Fi.** The devices don't have to be on the same network, or on any network at all. It works offline, at home, on the train, anywhere.
- **Fast.** The phone finds the laptop over Bluetooth, then both switch to a direct 5 GHz Wi-Fi link for the transfer itself: about 40–60 MB/s, so a 90 MB video takes under two seconds.
- **Your Wi-Fi stays yours.** If the laptop is connected to a network, it reconnects on its own after the transfer.

The PIN and the Accept step stay, so nobody can send you files without you seeing them first. This is a fork of [nozwock/packet][upstream].

## Installation

This version isn't on Flathub, so you build it from this repository with `flatpak-builder`:

```sh
git clone https://github.com/Spacerocket007/packet
cd packet
flatpak-builder --user --install --install-deps-from=flathub --force-clean \
    build-flatpak build-aux/io.github.nozwock.Packet.Devel.json
flatpak run io.github.nozwock.Packet.Devel
```

`flatpak-builder` comes from your distribution (`flatpak-builder` on Debian/Ubuntu, Fedora and Arch), and Flathub must be added as a remote. The first build takes a while because it downloads the GNOME SDK.

To update later, run `git pull` and the same `flatpak-builder` command again.

## Requirements

- **Bluetooth** turned on, on both devices.
- For **fast transfers without a shared network**: a Wi-Fi card that can run a hotspot (most Intel and recent cards can). Open *Preferences → Without a Shared Network* and click **Set Up** once. It installs `hostapd`, `dnsmasq` and a small helper that starts the direct Wi-Fi link, and asks for your password.

Without that setup, Packet still works over a shared Wi-Fi network with mDNS, like the original.

### Known limitations

- **Sending from the laptop to a phone** still goes through the shared Wi-Fi network and can be slow. Receiving is the fast direction.
- While a fast transfer runs on a laptop connected to a 2.4 GHz network, the Wi-Fi connection pauses for a few seconds so the direct link can use 5 GHz. Turn on *Keep Wi-Fi Connected* to avoid that, at the cost of speed.
- The phone may show a Bluetooth pairing request; you can ignore it.

## Translations

<!--
If you'd like to help translate Packet to your native language, you can do so using the [Weblate][translation-platform] platform.

[![Translation status][translation-status-widget]][translation-platform]
-->

Weblate is no longer available as the project was permanently deleted (nozwock/packet#116), but you can still contribute translations locally:

1. Edit an existing translation in [`po/`](po/) (sync it with [`po/packet.pot`](po/packet.pot) using your editor's "Update from POT" feature if needed), or create a new one from the template using a gettext PO editor such as [Poedit] or [Gtranslator].
2. Submit your changes by opening a Pull Request, or attach the `.po` file in a new issue and it will be committed on your behalf.

## FAQ

#### Can't send to app from other devices

Your firewall may be blocking Packet's port. Enable *Static Port* in Preferences and allow it through the firewall. See issue [#35](https://github.com/nozwock/packet/issues/35).

#### "Couldn't open files"

This error occurs if the file is invalid (e.g. empty) or, on Flatpak, if you're sending files (via the Nautilus plugin) from a location Packet can't access.

Consider granting "All system files" access via Flatseal to allow sending from any location. See [Downloads folder keeps resetting](#downloads-folder-keeps-resetting) for details.

#### Downloads folder keeps resetting

In Flatpak, folder access is temporary and resets after a session restart because static access can't be requested. To set a permanent downloads folder, grant access in advance using Flatseal or run:

```sh
flatpak override --user io.github.nozwock.Packet --filesystem='/path/to/your/folder/here'
```

## Plugin Requirements

<!-- Don't change the heading since a link to it is being used in the app. -->

To use the Nautilus plugin, install the required packages:

- Ubuntu/Debian:\
`sudo apt install python3-dbus python3-nautilus`
- Fedora:\
`sudo dnf install python3-dbus nautilus-python`
- Arch:\
`sudo pacman -S python-dbus nautilus-python`
- Fedora Silverblue (rpm-ostree):\
`rpm-ostree install python3-dbus nautilus-python`

## Building

See [CONTRIBUTING.md](CONTRIBUTING.md) for instructions on how to build, and run the project.

## D-Bus API

Packet exposes a session D-Bus interface for external integrations (e.g. desktop extensions, scripts), currently providing read-only configured device name and read/write device visibility:

- **Service:** `io.github.nozwock.Packet.Api`
- **Object Path:** `/io/github/nozwock/Packet`
- **Interface:** `io.github.nozwock.Packet1`

The interface can be introspected from a running instance of Packet using tools like [D-spy].

## Acknowledgments
- [nozwock][upstream] for Packet itself; this fork only adds offline transfers.
- [Dominik Baran][dominik] for creating the icon and working on the app's design.
- [NearDrop][neardrop] for reverse-engineering the closed-source Quick Share implementation in Android's GMS.
- [rquickshare] for their internal Rust implementation of the Quick Share protocol.

## Code of Conduct
Packet follows the [GNOME Code of Conduct][gnome-coc].

[d-spy]: https://flathub.org/en/apps/org.gnome.dspy
[poedit]: https://poedit.net/
[gtranslator]: https://wiki.gnome.org/Apps/Gtranslator
[translation-platform]: https://hosted.weblate.org/engage/packet/
[translation-status-widget]: https://hosted.weblate.org/widget/packet/multi-auto.svg
[dominik]: https://gitlab.gnome.org/wallaby
[neardrop]: https://github.com/grishka/NearDrop/
[rquickshare]: https://github.com/Martichou/rquickshare/
[upstream]: https://github.com/nozwock/packet
[gnome-coc]: https://conduct.gnome.org/
