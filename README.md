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
- For **fast transfers without a shared network**: a Wi-Fi card that can run a hotspot (most Intel and recent cards can). Packet offers a one-time setup on first start (also under *Preferences → Without a Shared Network → Set Up*). It asks for your password once to install `hostapd`, `dnsmasq` and a small helper that starts the direct Wi-Fi link.

Without that setup, Packet still works over a shared Wi-Fi network with mDNS, like the original.

[upstream]: https://github.com/nozwock/packet
