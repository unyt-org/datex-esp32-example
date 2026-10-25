#![feature(yield_expr)]
#![feature(gen_blocks)]
#![no_std]
#![no_main]
extern crate alloc;

use core::time::Duration;
use datex_embedded::core::macros::Datex;
use datex_embedded::core::runtime::Runtime;
use datex_embedded::core::task::sleep;
use datex_embedded::core::traits::convert_value::ConvertValue;
use datex_embedded::esp::context::Esp32Context;
use esp_hal::gpio::{Io, Level, Output, OutputConfig, OutputPin};
use log::info;

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime, ctx: Esp32Context) {
    info!("DATEX runtime version: {}", runtime.version());
    info!("ctx: {:?}", ctx);

    loop {
        // print com hub connection information every 5 seconds
        runtime.com_hub().print_metadata();
        sleep(Duration::from_secs(5)).await;
    }
}