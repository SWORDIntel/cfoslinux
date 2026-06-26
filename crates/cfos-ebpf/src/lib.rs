#![no_std]
#![no_main]

use aya_ebpf::{
    bindings::TC_ACT_PIPE,
    macros::{classifier, map},
    maps::Array,
    programs::TcContext,
};
use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};

#[repr(C)]
pub struct TrafficCounters {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[map]
pub static STATS: Array<TrafficCounters> = Array::with_max_entries(1, 0);

#[classifier]
pub fn count_ingress(ctx: TcContext) -> i32 {
    count_rx(ctx).unwrap_or(TC_ACT_PIPE)
}

#[classifier]
pub fn count_egress(ctx: TcContext) -> i32 {
    count_tx(ctx).unwrap_or(TC_ACT_PIPE)
}

fn count_rx(ctx: TcContext) -> Result<i32, i32> {
    let counters = STATS.get_ptr_mut(0).ok_or(TC_ACT_PIPE)?;
    unsafe {
        let rx = &mut (*counters).rx_bytes as *mut u64;
        write_volatile(rx, read_volatile(rx).wrapping_add(ctx.len() as u64));
    }
    Ok(TC_ACT_PIPE)
}

fn count_tx(ctx: TcContext) -> Result<i32, i32> {
    let counters = STATS.get_ptr_mut(0).ok_or(TC_ACT_PIPE)?;
    unsafe {
        let tx = &mut (*counters).tx_bytes as *mut u64;
        write_volatile(tx, read_volatile(tx).wrapping_add(ctx.len() as u64));
    }
    Ok(TC_ACT_PIPE)
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}
