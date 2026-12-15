# Packet

Quick Share for Linux: send and receive files with Android phones, no shared Wi-Fi needed.

<div align="center">
    <img src="docs/screenshot.png" alt="Packet main window with a phone under Nearby" width="360" />
</div>

## About this fork

**Quick Share between Android and Linux, in both directions, without a shared network.** Check the code, accept, done.

- **No pairing.** The phone and laptop never need to be paired over Bluetooth beforehand.
- **No shared Wi-Fi.** The devices don't have to be on the same network, or on any network at all. It works offline: at home, on the train, anywhere.
- **Fast.** Devices find each other over Bluetooth, then establish a direct 5 GHz Wi-Fi connection for the files: about 40–70 MB/s, so a 2 GB file takes around half a minute.
- **Your Wi-Fi stays yours.** If the laptop is connected to a network, it reconnects on its own after the transfer.

The code check and the Accept step stay, so nobody can send you files without you seeing them first. This is a fork of [nozwock/packet][upstream].

### Receiving from a phone

On the phone, share a file with Quick Share and pick the laptop. Compare the code, accept on the laptop, and the file lands in your Downloads folder.

### Sending to a phone

Open Packet with the phone unlocked and its Quick Share visibility set to *Everyone*. The phone shows up under **Nearby** on the main screen within a few seconds. Tap it, pick files, and accept on the phone. You can also drop files on the window first and press **Send To…**.

While a send gets going, the device card says what is happening: connecting over Bluetooth, waiting for you to accept, setting up the direct Wi-Fi connection, then the time left.

If a send runs slowly, for example while the phone has a weak mobile signal, Packet says why and offers **Make it faster**: it starts its own Wi-Fi for the transfer. Scan its QR code with the phone once; after that the phone joins it by itself. This needs the setup under [Requirements](#requirements). Make it faster is optional: Packet offers it only when a send is slow. Why weak mobile data slows down a direct Wi-Fi link: [docs/slow-sends-on-mobile-data.md](docs/slow-sends-on-mobile-data.md). So far I could only confirm this on my Galaxy S23; please [share how sends to your phone go](docs/slow-sends-on-mobile-data.md#other-phones-please-report), slow or not.

### In the COSMIC panel

On the COSMIC desktop, Packet lives in the top panel. The applet starts Packet in the background when you log in (no separate auto-start), and its dropdown shows your visibility, the devices nearby and every request and send:

- **Send:** *Files* on a device card opens the file picker and sends. From any file manager, right-click files → *Open With* → *Packet*: with one device nearby they go straight to it, otherwise the window opens to pick one. The window stays closed for the rest; the steps (code, Wi-Fi setup, time left) show in the panel. (Dragging onto the panel isn't possible yet: COSMIC's panel doesn't pass drags on to applets.)
- **Receive:** a dot on the icon means someone wants to send you something. Check the code and accept right in the dropdown.
- **The window** opens on the very first start for the setup, and after that only with *Open Packet*. Closing it puts Packet back in the panel; quit from the dropdown.

The panel icon is a separate download in each release (see [Installation](#installation)). Packet can read (not change) your home folder, so files from the file manager can be sent.

**Why COSMIC only?** A classic tray icon, as GNOME (with an extension), KDE and others offer it, can only show a plain text menu: no device cards, codes or progress. COSMIC lets a program put its own popup in the panel, which is what this applet is. On other desktops Packet is used from its window.

### Visible or hidden

The switch next to *Ready* at the bottom of the window (also in the panel dropdown and in Preferences) decides whether devices nearby can find this computer. Hidden, Packet stops advertising itself over Bluetooth and turns down connections. Phones nearby may then not show up in Packet either, so switch back to visible to send.

## Installation

Download the newest release from the [Releases page][releases]:

1. **Packet:** download `Packet-x86_64.flatpak` and install it:

   ```sh
   flatpak install --user Packet-x86_64.flatpak
   ```

   Flathub must be added as a remote (most distributions do this already); the GNOME runtime Packet needs comes from there.

2. **Panel icon (COSMIC only, optional):** download `cosmic-applet-packet-x86_64.tar.gz`, unpack it and run `./install.sh` inside. Then add it under *Settings → Desktop → Panel → Configure panel applets*.

To update, download and install the newer release the same way.

### Building it yourself

```sh
git clone https://github.com/Spacerocket007/packet
cd packet
flatpak-builder --user --install --install-deps-from=flathub --force-clean --delete-build-dirs \
    build-flatpak build-aux/io.github.spacerocket007.Packet.json
flatpak run io.github.spacerocket007.Packet
```

`flatpak-builder` comes from your distribution (`flatpak-builder` on Debian/Ubuntu, Fedora and Arch). The first build takes a while because it downloads the GNOME SDK. `--delete-build-dirs` removes each build's working folder afterwards; without it, every build keeps tens of gigabytes in `.flatpak-builder`. `build-aux/io.github.spacerocket007.Packet.Devel.json` builds the development version instead, which can be installed next to the release one; for quick rebuilds while working on the code, `build-aux/dev.sh build` and `build-aux/dev.sh run` rebuild only what changed and run the result without installing it.

The panel icon builds from the source with `cosmic-applet/install.sh` (needs Rust, [rustup.rs](https://rustup.rs)).

## Requirements

- **Bluetooth** turned on, on both devices.
- **NetworkManager**, which Packet uses to join the phone's direct Wi-Fi network when sending.
- For **receiving without a shared network**: a Wi-Fi card that can run a hotspot (most Intel and recent cards can). Packet offers a one-time setup on first start (also under *Preferences → Without a Shared Network*). It asks for your password once to install `hostapd`, `dnsmasq` and a small helper that starts the direct Wi-Fi connection.

Without that setup, files from the phone come over Bluetooth only, which is slow.

On Ubuntu, if the log says `failed to open pidfile /run/packet-hotspot/dnsmasq.pid: Permission denied`, update Packet and run *Set Up* again under *Preferences → Without a Shared Network*. The updated helper uses a path allowed by AppArmor.

If you turn off *Direct Connection* in Preferences, Packet works only with phones on your Wi-Fi network, like the original app.

[upstream]: https://github.com/nozwock/packet
[releases]: https://github.com/Spacerocket007/packet/releases
