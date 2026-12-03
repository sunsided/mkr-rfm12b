# RFM12B on an Arduino MKR WiFi 1010

Example firmware for the [`rfm12b`](https://github.com/sunsided/rfm12b) driver. One MKR drives
two RFM12B radios. About once per second, radio A sends `ping` to radio B, then B sends
`pong` to A.

In 2013, I tried to get these exact two modules (with their exact two wire antennas) to talk to
each other, in order to send control commands to a robotics platform. I remember it working fine
until one morning it didn't, and I never found out why. What's left of that is
[avr-rfm12](https://github.com/sunsided/avr-rfm12), and going by the logs in there, the receiver
got exactly one packet per power-up and then went silent
([post-mortem](https://github.com/sunsided/avr-rfm12/blob/master/EPILOGUE.md)). This is the second
attempt.

![Desk with the MKR, both radios and a laptop that runs SDR++](docs/desk.jpg)

![Spectrum and waterfall in SDR++ with two tones near 433.91 and 434.09 MHz](docs/sdrpp.jpg)

The packets in SDR++, received with an RTL-SDR. The radios use FSK around 434.0 MHz, so each
packet shows up as two tones, 90 kHz below and above the center. Each line in the waterfall is
one `ping` and `pong` pair.

![Frequency over time of a ping and a pong packet, with the decoded bytes](docs/packets.png)

The same packets, decoded from a baseband recording: the upper tone is a 1, the lower tone is a 0.

## Run

The wiring table is at the top of [`src/main.rs`](src/main.rs). Connect a CMSIS-DAP probe to the
MKR, set its ID in `.cargo/config.toml`, then run:

```shell
cargo run --release
```

This overwrites the Arduino bootloader. The log shows the result of each packet:

```text
[INFO ] A to B: b"ping" ok
[INFO ] B to A: b"pong" ok
```

## License

Licensed under your choice of [EUPL-1.2](LICENSE-EUPL), [Apache-2.0](LICENSE-APACHE) or
[MIT](LICENSE-MIT).
