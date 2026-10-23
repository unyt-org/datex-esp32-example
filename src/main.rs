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

    let door = Door::new(ctx.peripherals.GPIO5);
    let value = door.to_value();
    info!("door: {}", value);


    loop {
        // print com hub connection information every 5 seconds
        runtime.com_hub().print_metadata();
        sleep(Duration::from_secs(5)).await;
    }
}

#[derive(Datex)]
#[datex(no_deserialize)]
pub struct Door {
    is_open: bool,

    #[datex(skip)]
    open_output: Output<'static>,
}

/*
entity Door = {
    is_open: bool,
}

with impl (

)

with impl Destroy (

);

contract Destroy {

}


contract Door {
    owned function open(&mut self) ([native]) // &mut it works for actual local values or locked shared mutex, for conversion 'x -> &x, the value would be needed to be locked locally during the function duration
    // function open('mut shared Door) ([native]) // 'mut it works only for shared references and could be called concurrently while modifying the value
    // indicates that this function is called locally on the owner of the value.
    // No effect for local values (but can only be called if the function body is available for the caller)
    // For shared values:

    shared mut X      -> &mut X
    'mut shared mut X -> &mut X
    'shared mut X     -> &mut X
    &mut X            -> &mut X

    shared X !
    &x !

    function get_is_open(&self) -> boolean (
        self.is_open
    )

    // do we need sth like this:
    function open(&mut shared it) ([native]) = $1234567890 // &mut 'it indicates a local (unique) reference to a *shared* value. Can never be called with local values, but enforces unique reference
}

contract Destroy for Door {
    ...
}


//////////////////////////////////////////

const x = shared function x() (

); $x()


const door = shared Door {};
door->open();

/// how to enforce we cannot create a new value without going via constructor:
type Door = {
    is_open: bool, // normal property, allows struct to be created with {...}
    _is_open: bool, // completely private, not visible from outside, prevents creation of new value,
    _: null, // empty placeholder value (marker) to prevent outside instantiation?
};

contract Door {
    shared function create() ([native]) = $1234567890
}


$x = 'shared Type<{create: function() ()}>

$x.create -> &function

// read - write flags for values and functions

shared function create() -> Door (

)

const d1 = Door {}; // compiler error, e.g. Door contains private properties and cannot be instantiated
const d2 = Door.new(); // okay

/// MUTEX locking:
const x: shared mut<mutex> X = shared mut<mutex> X;
with x {
    // x can be accessed here as &mut X while locked
    x: &mut X;
    x->open();
}

**/

// #[datex]
// impl Door {
//     // Opens the door by setting the output high for 1 second, then low again.
//     pub async fn open(&mut self) {
//         self.is_open = true;
//         self.open_output.set_high();
//         sleep(Duration::from_secs(1)).await;
//         self.open_output.set_low();
//         self.is_open = false;
//     }
// }

impl Door {
    pub fn new(gpio: impl OutputPin + 'static) -> Self {
        Door {
            is_open: false,
            open_output: Output::new(gpio, Level::High, OutputConfig::default())
        }
    }
}