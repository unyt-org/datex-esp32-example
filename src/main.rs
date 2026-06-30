#![no_std]
#![no_main]

use core::time::Duration;
use datex_embedded::core::runtime::Runtime;
use datex_embedded::core::{task::sleep};
use log::info;

#[datex_embedded::main("../config.dx")]
async fn main(runtime: Runtime) {
    info!("DATEX runtime version: {}", runtime.version());

    loop {
        // print com hub connection information every 5 seconds
        runtime.com_hub().print_metadata();
        sleep(Duration::from_secs(5)).await;
    }
}