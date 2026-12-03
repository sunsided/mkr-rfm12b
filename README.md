# RFM12B on an Arduino MKR WiFi 1010

[![rfm12b on crates.io][crates-image]][crates-link]
![Board][board-image]
![Radio][radio-image]
![MSRV][msrv-image]
[![EUPL 1.2 licensed][license-image]](LICENSE)

Example firmware for the [`rfm12b`](https://github.com/sunsided/rfm12b) driver. One MKR drives
two RFM12B radios. Once per second, radio A wants to send `ping` and radio B wants to send `pong`,
both at the same time, so they have to sort out who goes first using collision detection and avoidance.

They do so at 434.0 MHz, in the 433 MHz ISM band (433.05 to 434.79 MHz), which they share with
remote controls, weather stations and the radio amateurs, whose 70 cm band covers it. In Germany,
anyone may transmit there with up to 10 mW ERP for at most 10 % of the time, or with up to 1 mW
without that limit
([Vfg. 91/2025](https://www.bundesnetzagentur.de/DE/Fachthemen/Telekommunikation/Frequenzen/Allgemeinzuteilungen/_DL/vfg91_2025.pdf?__blob=publicationFile&v=3),
bands 44a and 44b). Each radio is on the air for about 2 % of the time, at its lowest output power.
Other countries have other rules.

In 2013, I tried to get these exact two modules (with their exact two wire antennas) to talk to
each other, in order to send control commands to a robotics platform. I remember it working fine
until one morning it didn't, and I never found out why. What's left of that is
[avr-rfm12](https://github.com/sunsided/avr-rfm12), and going by the logs in there, the receiver
got exactly one packet per power-up and then went silent. This is the second attempt.

![Desk with the MKR, both radios and a laptop that runs SDR++](docs/desk.jpg)

<sub>Ignore the [radar module](https://github.com/sunsided/acconeer-a121) on the left, it is only
there to make the setup unnecessarily complicated.</sub>

![Spectrum and waterfall in SDR++ with two tones near 433.91 and 434.09 MHz](docs/sdrpp.jpg)

The packets in SDR++, received with a Nooelec NESDR Nano 2. The radios use FSK around 434.0 MHz, so each
packet shows up as two tones, 90 kHz below and above the center. Each line in the waterfall is
one `ping` and `pong` pair, recorded before the radios confirmed their packets.

![Frequency over time of a ping and a pong packet, with the decoded bytes](docs/packets.png)

The same packets, decoded from a baseband recording: the upper tone is a 1, the lower tone is a 0.

## CSMA/CA

Both radios use the same frequency, and a radio can't listen while it sends, so it never notices a
collision by itself. The usual answer is CSMA/CA (carrier-sense multiple access with collision
avoidance), which is also what Wi-Fi does:

1. **Wait** for a random number of 10 ms steps, and keep receiving in the meantime.
2. **Listen:** if the signal strength says that somebody else is sending, start over.
3. **Send** the packet.
4. **Confirm:** the other radio checks the CRC and answers only if the packet is intact.
5. **Repeat** without a confirmation, with twice as many steps to choose from.

```mermaid
sequenceDiagram
    participant A as Radio A
    participant B as Radio B
    Note over A,B: both want to send
    Note over A: waits 1 step
    Note over B: waits 3 steps
    A->>B: ping #1
    B->>A: confirmation
    Note over B: channel is free again
    B->>A: pong #1
    A->>B: confirmation
```

A collision needs both radios to pick the same step. With 8 steps to choose from, that should happen
in 12.5 % of the cases. In a test of about three minutes, 19 of 160 packets in each direction (11.9 %)
needed a second attempt, and all of them arrived.

![Waterfall in SDR++ with one exchange per second, the newest one split in two](docs/resend.jpg)

The random waits are visible in the waterfall, where the newest line is at the top. The top exchange
is split in two, about 0.16 s apart: most likely a collision, followed by the repeated packets.

Packets have no addresses, so this only works with two radios. The code is in
[`src/node.rs`](src/node.rs).

## Wiring

![Wiring of the MKR and both radios](docs/wiring.svg)

Power, ground and SPI are daisy-chained from the MKR through one radio to the other. `SEL` and `IRQ`
go directly to the MKR. Each radio also needs a wire of 165 mm as its antenna.

## Run

Connect a CMSIS-DAP probe to the MKR, set its ID in `.cargo/config.toml`, then run:

```shell
cargo run --release
```

This overwrites the Arduino bootloader. The log shows the result of each packet:

```text
[INFO ] B: received b"ping" #1
[INFO ] A: b"ping" #1 confirmed, attempt 1
```

## License

[EUPL-1.2](LICENSE)

[crates-image]: https://img.shields.io/crates/v/rfm12b?label=rfm12b
[crates-link]: https://crates.io/crates/rfm12b
[board-image]: https://img.shields.io/badge/board-Arduino_MKR_WiFi_1010-00979D?logo=arduino&logoColor=white
[radio-image]: https://img.shields.io/badge/radio-433_MHz-orange
[msrv-image]: https://img.shields.io/badge/rustc-1.88+-blue.svg
[license-image]: https://img.shields.io/badge/License-EUPL_1.2-blue.svg
