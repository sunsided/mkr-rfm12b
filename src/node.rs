//! A radio node that avoids collisions with CSMA/CA and confirms packets.
//!
//! CSMA/CA stands for carrier-sense multiple access with collision avoidance. This is a simple
//! form of it, without the channel reservation (RTS/CTS) of Wi-Fi.
//!
//! - **Avoid:** a node waits for a random time, then sends only if the channel is free.
//! - **Detect:** the receiver checks the CRC and confirms only intact packets.
//! - **Recover:** without a confirmation, the sender waits for a longer random time and repeats
//!   the packet.
//!
//! A data packet is `D`, a sequence number and the text. A confirmation is `A` and the sequence
//! number.

use crate::time::{YieldingDelay, now_ms};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::SpiDevice;
use rfm12b::asynch::Rfm12b;
use rfm12b::registers::PowerManagement;
use rfm12b::{Error, LengthCrc};

/// First byte of a data packet.
const DATA: u8 = b'D';

/// First byte of a confirmation.
const ACK: u8 = b'A';

/// Longest text in a data packet, in bytes.
const MAX_TEXT: usize = 8;

/// Both nodes want to send at each multiple of this time, in milliseconds.
const SEND_INTERVAL_MS: u32 = 1_000;

/// Number of times that a node tries to send a packet.
const MAX_ATTEMPTS: u32 = 4;

/// Step of the random wait, in milliseconds.
///
/// The first byte of a packet arrives about 8 ms after its sender stopped to listen. A node that
/// waits one step longer receives that packet instead of disturbing it.
const SLOT_MS: u32 = 10;

/// Number of steps to choose from before the first attempt. Doubles with each attempt.
const FIRST_SLOTS: u32 = 8;

/// Time for the receiver to start and to measure the signal strength, in milliseconds.
const SENSE_MS: u32 = 1;

/// Longest wait for a confirmation, in milliseconds. A confirmation takes about 8 ms.
const ACK_TIMEOUT_MS: u32 = 25;

/// A radio that exchanges confirmed packets with one other radio.
// shortcut: packets have no address, add one when more than two nodes share the channel.
pub struct Node<SPI, IRQ> {
    /// Name for the log.
    name: &'static str,
    /// The radio.
    radio: Rfm12b<SPI, IRQ, YieldingDelay>,
    /// State of the random number generator. Never zero.
    random: u32,
    /// Sequence number of the last packet that this node sent.
    sequence: u8,
    /// Sequence number of the last packet that this node received.
    last_received: Option<u8>,
}

impl<SPI: SpiDevice, IRQ: Wait> Node<SPI, IRQ> {
    /// Creates a node. Each node needs a different `seed`, which must not be zero.
    pub fn new(name: &'static str, radio: Rfm12b<SPI, IRQ, YieldingDelay>, seed: u32) -> Self {
        Self {
            name,
            radio,
            random: seed,
            sequence: 0,
            last_received: None,
        }
    }

    /// Sends `text` once per interval, and receives the rest of the time.
    pub async fn run(&mut self, text: &[u8]) -> ! {
        self.init().await;

        loop {
            let wait = SEND_INTERVAL_MS - now_ms() % SEND_INTERVAL_MS;
            self.listen(wait, None).await;
            self.send(text).await;
        }
    }

    /// Initializes the radio. Logs each failure and tries again until the radio answers.
    async fn init(&mut self) {
        while let Err(error) = self.radio.init().await {
            defmt::error!(
                "{}: init failed: {}",
                self.name,
                defmt::Debug2Format(&error)
            );
            YieldingDelay.delay_ms(SEND_INTERVAL_MS).await;
        }

        defmt::info!("{}: init ok", self.name);
    }

    /// Sends a packet until the other node confirms it.
    async fn send(&mut self, text: &[u8]) {
        self.sequence = self.sequence.wrapping_add(1);

        for attempt in 1..=MAX_ATTEMPTS {
            let backoff = SLOT_MS * self.random_below(FIRST_SLOTS << (attempt - 1));
            self.listen(backoff, None).await;

            if self.channel_busy().await {
                defmt::info!("{}: channel busy, waiting", self.name);
                continue;
            }

            self.transmit(DATA, self.sequence, text).await;

            if self.listen(ACK_TIMEOUT_MS, Some(self.sequence)).await {
                defmt::info!(
                    "{}: {=[u8]:a} #{} confirmed, attempt {}",
                    self.name,
                    text,
                    self.sequence,
                    attempt
                );
                return;
            }

            defmt::warn!("{}: #{} not confirmed", self.name, self.sequence);
        }

        defmt::error!("{}: gave up on #{}", self.name, self.sequence);
    }

    /// Receives for `duration_ms` and confirms data packets.
    ///
    /// Returns `true` as soon as the confirmation for the sequence number `expected` arrives.
    async fn listen(&mut self, duration_ms: u32, expected: Option<u8>) -> bool {
        let start = now_ms();
        // Text, packet type, sequence number, length and CRC.
        let mut buffer = [0; MAX_TEXT + 5];

        loop {
            let remaining = duration_ms.saturating_sub(now_ms().wrapping_sub(start));

            if remaining == 0 {
                return false;
            }

            let result = self
                .radio
                .receive_frame(&LengthCrc, &mut buffer, Some(remaining))
                .await;

            match result {
                Ok(&[ACK, sequence]) if expected == Some(sequence) => return true,
                Ok(&[DATA, sequence, ref text @ ..]) => self.accept(sequence, text).await,
                Ok(_) | Err(Error::Timeout) => {}
                Err(Error::Frame(_)) => defmt::warn!("{}: ignored a damaged packet", self.name),
                Err(Error::Reset) => self.init().await,
                Err(error) => defmt::error!(
                    "{}: receive failed: {}",
                    self.name,
                    defmt::Debug2Format(&error)
                ),
            }
        }
    }

    /// Confirms an intact data packet.
    async fn accept(&mut self, sequence: u8, text: &[u8]) {
        self.transmit(ACK, sequence, &[]).await;

        // The sender repeats a packet if the confirmation got lost.
        if self.last_received.replace(sequence) == Some(sequence) {
            defmt::info!("{}: #{} received again", self.name, sequence);
        } else {
            defmt::info!("{}: received {=[u8]:a} #{}", self.name, text, sequence);
        }
    }

    /// Transmits a packet. Logs a failure; the missing confirmation then causes a repetition.
    async fn transmit(&mut self, kind: u8, sequence: u8, text: &[u8]) {
        let mut packet = [0; MAX_TEXT + 2];
        let text = &text[..text.len().min(MAX_TEXT)];
        packet[0] = kind;
        packet[1] = sequence;
        packet[2..2 + text.len()].copy_from_slice(text);

        if let Err(error) = self
            .radio
            .transmit_frame(&LengthCrc, &packet[..2 + text.len()])
            .await
        {
            defmt::error!(
                "{}: send failed: {}",
                self.name,
                defmt::Debug2Format(&error)
            );
        }
    }

    /// Checks if another transmitter is on the air.
    ///
    /// Leaves the receiver on. The next transmission or reception changes that.
    async fn channel_busy(&mut self) -> bool {
        let receive = PowerManagement::new().with_dc(true).with_er(true);

        if self.radio.write_register(receive).await.is_err() {
            return true;
        }

        YieldingDelay.delay_ms(SENSE_MS).await;

        self.radio
            .status()
            .await
            .map_or(true, |status| status.signal())
    }

    /// Returns a random number below `limit` (xorshift32).
    fn random_below(&mut self, limit: u32) -> u32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random % limit
    }
}
