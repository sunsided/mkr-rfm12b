//! A millisecond clock on `SysTick`.

use core::sync::atomic::{AtomicU32, Ordering};
use cortex_m::peripheral::SYST;
use cortex_m::peripheral::syst::SystClkSource;
use embassy_futures::yield_now;
use embedded_hal_async::delay::DelayNs;

/// CPU clock cycles per millisecond (48 MHz).
const CYCLES_PER_MS: u32 = 48_000;

/// Milliseconds since [`start`]. Only the `SysTick` handler writes it.
static MILLIS: AtomicU32 = AtomicU32::new(0);

/// Counts the milliseconds.
#[cortex_m_rt::exception]
fn SysTick() {
    MILLIS.store(
        MILLIS.load(Ordering::Relaxed).wrapping_add(1),
        Ordering::Relaxed,
    );
}

/// Starts the clock.
pub fn start(syst: &mut SYST) {
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(CYCLES_PER_MS - 1);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

/// Milliseconds since [`start`]. Wraps around after 49 days.
pub fn now_ms() -> u32 {
    MILLIS.load(Ordering::Relaxed)
}

/// An async delay that lets other futures run while it waits. Rounds up to milliseconds.
pub struct YieldingDelay;

impl DelayNs for YieldingDelay {
    async fn delay_ns(&mut self, ns: u32) {
        let start = now_ms();

        // The current millisecond is partly over, so it does not count.
        while now_ms().wrapping_sub(start) <= ns.div_ceil(1_000_000) {
            yield_now().await;
        }
    }
}
