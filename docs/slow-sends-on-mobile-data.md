# Slow sends to a phone on weak mobile data

I found this in December 2026 on my Galaxy S23 (SM-S911W, Android 17, build `CP2A.260605.016.S911WVLU8GZIF`).

## What happens

The phone sets its TCP buffer sizes (`/proc/sys/net/ipv4/tcp_rmem`) from the network it uses for the internet (its *default network*), not from the network a connection actually goes over. On weak 2G (EDGE) the largest receive buffer is 35,040 bytes, so the phone takes in only about 17.5 KB at a time, even over a local Wi-Fi link that can do 70 MB/s.

- **Wi-Fi Direct** (the laptop joins the phone's direct Wi-Fi): this link never becomes the phone's default network, so the whole send keeps the 2G buffer and runs at about 4–8 MB/s instead of ~50 MB/s.
- **Packet's Wi-Fi** (the phone joins the laptop's hotspot, which has no internet): about 8 s after joining, the phone makes it its default network. The buffer grows to 16 MB and sends run at 56–72 MB/s. A connection opened before that switch keeps the small buffer (an 11 GB send stayed at 5.8 MB/s).

## Evidence

Phone on 2G (EDGE) only, no Wi-Fi:

```
$ adb shell cat /proc/sys/net/ipv4/tcp_rmem
4093	26280	35040
```

`adb shell dumpsys connectivity`, the EDGE network that carries the internet:

```
NetworkAgentInfo{... ni{MOBILE[EDGE] CONNECTED extra: internet.v6.telekom} ...
  TcpBufferSizes: 4093,26280,35040,4096,16384,35040 ...
```

The LTE network for calls (IMS) is up at the same time with `TcpBufferSizes: 2097152,6291456,16777216,...`, but the phone doesn't use those sizes, because that network isn't the default.

Phone on Packet's Wi-Fi, after it became the default network:

```
$ adb shell cat /proc/sys/net/ipv4/tcp_rmem
2097152	4194304	16777216
```

## What Packet does about it

- A send that is still slow 10 s in gets the "Sending slowly" message. Its *Why?* names the weak mobile signal.
- **Make it faster** starts Packet's own Wi-Fi. Packet sends over it only once the phone has been on it for 10 s (`SETTLE_SECS`), so the connection starts with the big buffer.
- When the phone asks the laptop to host the faster connection, Packet offers its Wi-Fi.

Make it faster is optional: Packet offers it only when a send is slow, and other sends work as before. I'm keeping it until it's clear which phones need it.

## Other phones: please report

So far I could only confirm this on my Galaxy S23. If you send to your phone with Packet, please [open an issue](https://github.com/Spacerocket007/packet/issues), whether your sends are slow or not, with:

- the phone model and Android version
- whether the phone was on mobile data (2G, 3G, 4G, 5G) or on a Wi-Fi with internet
- the speed Packet showed
- if you can, the output of the two commands below

That tells me whether other phones do the same.

## Checking another phone

With USB debugging on, run both commands once on mobile data only and once on a Wi-Fi:

```
adb shell cat /proc/sys/net/ipv4/tcp_rmem
adb shell dumpsys connectivity | grep -iE "TcpBufferSizes|NetworkAgentInfo"
```
