//! Arduino MKR `WiFi` 1010 firmware that sends packets between two RFM12B radios.
//!
//! Radio A sends `ping` to radio B, then B sends `pong` to A. The log (defmt over RTT) shows
//! the result of each packet.
//!
//! Wiring, named by the labels on the breakout board. Ignore its D numbers: they are for an
//! Arduino Uno. Leave its 5V pin open.
//!
//! | RFM12B | Radio A      | Radio B      |
//! |--------|--------------|--------------|
//! | SDI    | D8 (PA16)    | D8 (PA16)    |
//! | SCK    | D9 (PA17)    | D9 (PA17)    |
//! | SDO    | D10 (PA19)   | D10 (PA19)   |
//! | SEL    | D7 (PA21)    | D5 (PB11)    |
//! | IRQ    | D0 (PA22)    | D1 (PA23)    |
//! | 3V3    | VCC (3.3 V)  | VCC (3.3 V)  |
//! | GND    | GND          | GND          |
//! | ANT    | 165 mm wire  | 165 mm wire  |
//!
//! An XM125 radar can stay connected to D2, D3, D4, D11 and D12. The firmware holds its
//! `WAKE_UP` pin (D2) low, so the radar stays in low power.
#![no_std]
#![no_main]

use atsamd_hal as hal;
use defmt_rtt as _;
use panic_probe as _;

use core::cell::RefCell;
use core::future::ready;
use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use embassy_futures::join::join;
use embassy_futures::{block_on, yield_now};
use embedded_hal::spi::{ErrorType, MODE_0, Operation, SpiDevice};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_bus::spi::RefCellDevice;
use hal::clock::GenericClockController;
use hal::eic::Eic;
use hal::fugit::RateExtU32;
use hal::gpio::Pins;
use hal::pac::{CorePeripherals, Peripherals};
use hal::sercom::{Sercom1, spi};
use rfm12b::asynch::Rfm12b;
use rfm12b::{Band, Config, LengthCrc, OutputPower};

hal::bind_interrupts!(struct Irqs {
    EIC => hal::eic::InterruptHandler;
});

/// CPU clock cycles per microsecond (48 MHz).
const CYCLES_PER_US: u64 = 48;

/// Highest value of the 24-bit `SysTick` counter.
const SYSTICK_MAX: u32 = 0x00FF_FFFF;

/// Longest wait for a packet, in milliseconds.
const RECEIVE_TIMEOUT_MS: u32 = 500;

/// Pause between two rounds, in milliseconds.
const ROUND_INTERVAL_MS: u32 = 1_000;

/// Uses a blocking SPI device in async code. A transfer takes a few microseconds only.
struct BlockingSpi<T>(T);

impl<T: ErrorType> ErrorType for BlockingSpi<T> {
    type Error = T::Error;
}

impl<T: SpiDevice> embedded_hal_async::spi::SpiDevice for BlockingSpi<T> {
    fn transaction(
        &mut self,
        operations: &mut [Operation<'_, u8>],
    ) -> impl Future<Output = Result<(), Self::Error>> {
        ready(self.0.transaction(operations))
    }
}

/// An async delay that lets other futures run while it waits.
///
/// Needs a free-running `SysTick`. Polls must be less than 349 ms apart, which is the time of
/// one counter period.
struct YieldingDelay;

impl DelayNs for YieldingDelay {
    async fn delay_ns(&mut self, ns: u32) {
        let mut remaining = u64::from(ns.div_ceil(1_000)) * CYCLES_PER_US;
        let mut last = SYST::get_current();

        while remaining > 0 {
            yield_now().await;

            // SysTick counts down.
            let now = SYST::get_current();
            remaining = remaining.saturating_sub(u64::from(last.wrapping_sub(now) & SYSTICK_MAX));
            last = now;
        }
    }
}

/// Sets up the board and both radios, then exchanges packets forever.
#[cortex_m_rt::entry]
fn main() -> ! {
    let mut peripherals = Peripherals::take().expect("peripherals are taken once, here");
    let mut core = CorePeripherals::take().expect("core peripherals are taken once, here");
    let mut clocks = GenericClockController::with_internal_32kosc(
        peripherals.gclk,
        &mut peripherals.pm,
        &mut peripherals.sysctrl,
        &mut peripherals.nvmctrl,
    );
    let gclk0 = clocks.gclk0();
    let pins = Pins::new(peripherals.port);

    start_systick(&mut core.SYST);

    // Output pins start low.
    let _radar_wake_up = pins.pa10.into_push_pull_output();

    let sercom1_clock = clocks
        .sercom1_core(&gclk0)
        .expect("SERCOM1 clock is free at startup");
    let pads = spi::Pads::<Sercom1>::default()
        .data_out(pins.pa16)
        .sclk(pins.pa17)
        .data_in(pins.pa19);
    let spi = spi::Config::new(
        &peripherals.pm,
        peripherals.sercom1,
        pads,
        sercom1_clock.freq(),
    )
    .baud(2.MHz())
    .spi_mode(MODE_0)
    .enable();
    let bus = RefCell::new(spi);

    // Both chip selects must be high before the first transfer.
    let Ok(device_a) = RefCellDevice::new_no_delay(&bus, pins.pa21.into_push_pull_output());
    let Ok(device_b) = RefCellDevice::new_no_delay(&bus, pins.pb11.into_push_pull_output());

    let eic_clock = clocks.eic(&gclk0).expect("EIC clock is free at startup");
    let channels = Eic::new(&mut peripherals.pm, eic_clock, peripherals.eic)
        .into_future(Irqs)
        .split();
    let irq_a = channels.6.with_pin(pins.pa22.into_pull_up_interrupt());
    let irq_b = channels.7.with_pin(pins.pa23.into_pull_up_interrupt());

    // At 9.6 kbit/s, the host has 0.8 ms to serve a byte. The radios are side by side, so the
    // lowest power is enough.
    let config = Config::new(Band::Mhz433)
        .with_bit_rate(9_600)
        .expect("the radio supports 9.6 kbit/s")
        .with_output_power(OutputPower::Minus17_5Db);
    let mut radio_a = Rfm12b::new(BlockingSpi(device_a), irq_a, YieldingDelay, config);
    let mut radio_b = Rfm12b::new(BlockingSpi(device_b), irq_b, YieldingDelay, config);

    block_on(async {
        init("A", &mut radio_a).await;
        init("B", &mut radio_b).await;

        loop {
            exchange("A to B", &mut radio_a, &mut radio_b, b"ping").await;
            exchange("B to A", &mut radio_b, &mut radio_a, b"pong").await;
            YieldingDelay.delay_ms(ROUND_INTERVAL_MS).await;
        }
    })
}

/// Starts `SysTick` as a free-running counter at the CPU clock, for [`YieldingDelay`].
fn start_systick(syst: &mut SYST) {
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(SYSTICK_MAX);
    syst.clear_current();
    syst.enable_counter();
}

/// Initializes a radio. Logs each failure and tries again until the radio answers.
async fn init<SPI, IRQ, D>(name: &str, radio: &mut Rfm12b<SPI, IRQ, D>)
where
    SPI: embedded_hal_async::spi::SpiDevice,
    IRQ: Wait,
    D: DelayNs,
{
    while let Err(error) = radio.init().await {
        defmt::error!(
            "radio {}: init failed: {}",
            name,
            defmt::Debug2Format(&error)
        );
        YieldingDelay.delay_ms(ROUND_INTERVAL_MS).await;
    }

    defmt::info!("radio {}: init ok", name);
}

/// Sends `payload` from one radio to the other and logs the result.
async fn exchange<SPI, IRQ, D, SPI2, IRQ2, D2>(
    direction: &str,
    sender: &mut Rfm12b<SPI, IRQ, D>,
    receiver: &mut Rfm12b<SPI2, IRQ2, D2>,
    payload: &[u8],
) where
    SPI: embedded_hal_async::spi::SpiDevice,
    IRQ: Wait,
    D: DelayNs,
    SPI2: embedded_hal_async::spi::SpiDevice,
    IRQ2: Wait,
    D2: DelayNs,
{
    let mut buffer = [0; 64];

    // The receiver comes first, so it listens before the transmission starts.
    let (result, sent) = join(
        receiver.receive_frame(&LengthCrc, &mut buffer, Some(RECEIVE_TIMEOUT_MS)),
        sender.transmit_frame(&LengthCrc, payload),
    )
    .await;

    if let Err(error) = sent {
        defmt::error!(
            "{}: send failed: {}",
            direction,
            defmt::Debug2Format(&error)
        );
    }

    match result {
        Ok(packet) if packet == payload => defmt::info!("{}: {=[u8]:a} ok", direction, packet),
        Ok(packet) => defmt::error!("{}: wrong payload {=[u8]:a}", direction, packet),
        Err(error) => defmt::error!(
            "{}: receive failed: {}",
            direction,
            defmt::Debug2Format(&error)
        ),
    }
}
