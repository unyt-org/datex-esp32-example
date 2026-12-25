#![no_std]
use core::array;
use core::time::Duration;
use datex_embedded::core::task::sleep;
use esp_hal::gpio::{Input, Output};

const KEYPAD_KEYS: [[u8; 3]; 4] = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 0, 11]];

pub enum KeyEvent {
    Down(u8),
    Release { key: u8, duration: Duration },
}

#[derive(Default)]
pub struct KeyState {
    raw: bool,
    canditate: bool,
    stable: bool,
    samples: u8,
    pressed_when: Option<Duration>,
}

pub struct Keypad<'d> {
    rows: [Output<'d>; 4],
    cols: [Input<'d>; 3],

    keys: [[KeyState; 3]; 4],
}

const DEBOUNCE_SAMPLES: u8 = 3;

impl<'d> Keypad<'d> {
    pub fn new(rows: [Output<'d>; 4], cols: [Input<'d>; 3]) -> Self {
        Self {
            rows,
            cols,

            keys: array::from_fn(|_| array::from_fn(|_| KeyState::default())),
        }
    }

    pub async fn scan_matrix(&mut self) {
        for row in 0..4 {
            for pin in self.rows.iter_mut() {
                pin.set_high();
            }

            sleep(Duration::from_millis(2)).await;
            self.rows[row].set_low();
            sleep(Duration::from_millis(2)).await;

            for col in 0..3 {
                self.keys[row][col].raw = self.cols[col].is_low();
            }

            self.rows[row].set_high();
        }
    }

    pub fn update_after_scan<F>(&mut self, now: Duration, mut emit: F)
    where
        F: FnMut(KeyEvent),
    {
        for row in 0..4 {
            for col in 0..3 {
                let state = &mut self.keys[row][col];
                if state.raw != state.canditate {
                    state.canditate = state.raw;
                    state.samples = 1;
                } else {
                    state.samples = state.samples.saturating_add(1);
                }

                if state.samples < DEBOUNCE_SAMPLES || state.stable == state.canditate {
                    continue;
                }

                state.stable = state.canditate;

                let key = KEYPAD_KEYS[row][col];
                if state.stable {
                    state.pressed_when = Some(now);
                    emit(KeyEvent::Down(key))
                } else {
                    if let Some(pressed_when) = state.pressed_when.take() {
                        emit(KeyEvent::Release {
                            key,
                            duration: now.saturating_sub(pressed_when),
                        });
                    }
                }
            }
        }
    }
}
