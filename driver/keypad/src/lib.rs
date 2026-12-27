#![no_std]
use core::array;
use core::time::Duration;
use datex_embedded::core::task::sleep;
use esp_hal::gpio::{Input, Output};

const KEYPAD_KEYS: [[u8; 3]; 4] = [[1, 2, 3], [4, 5, 6], [7, 8, 9], [10, 0, 11]];

pub enum InputCmd {
    Read,
    Write,
}

pub struct GivenInput<const N: usize> {
    pub given: bool,
    pub buff: [char; N],
}

impl<const N: usize> Default for GivenInput<N> {
    fn default() -> Self {
        GivenInput {
            given: false,
            buff: ['\0'; N],
        }
    }
}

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

const MULTITAP_TIMEOUT_MS: u64 = 500;
const CHAR_MAP: [&[char]; 12] = [
    &[' ', '0'],
    &['.', ',', '?', '!', '1'],
    &['a', 'b', 'c', '2'],
    &['d', 'e', 'f', '3'],
    &['g', 'h', 'i', '4'],
    &['j', 'k', 'l', '5'],
    &['m', 'n', 'o', '6'],
    &['p', 'q', 'r', 's', '7'],
    &['t', 'u', 'v', '8'],
    &['w', 'x', 'y', 'z', '9'],
    &['*'],
    &['#'],
];

pub struct MultiTapInput {
    last_key: Option<u8>,
    tap_idx: usize,
    last_press_ms: u64,
    buffer: [char; 64],
    pub len: usize,
}

impl MultiTapInput {
    pub fn new() -> Self {
        Self {
            last_key: None,
            tap_idx: 0,
            last_press_ms: 0,
            buffer: ['\0'; 64],
            len: 0,
        }
    }

    pub fn press(&mut self, key: u8, now_ms: u64) {
        if key > 11 {
            // error would be nicer
            return;
        }

        let same_key = self.last_key == Some(key);
        let within_tmeout = now_ms.saturating_sub(self.last_press_ms) < MULTITAP_TIMEOUT_MS;

        if same_key && within_tmeout {
            self.tap_idx = (self.tap_idx + 1) % CHAR_MAP[key as usize].len();
        } else {
            self.commit_pending();
            self.last_key = Some(key);
            self.tap_idx = 0;
        }

        self.last_press_ms = now_ms;
        let ch = CHAR_MAP[key as usize][self.tap_idx];
        if self.len < self.buffer.len() {
            self.buffer[self.len] = ch;
        }
    }

    pub fn tick(&mut self, now_ms: u64) {
        if self.last_key.is_some()
            && now_ms.saturating_sub(self.last_press_ms) >= MULTITAP_TIMEOUT_MS
        {
            self.commit_pending();
        }
    }

    fn commit_pending(&mut self) {
        if self.last_key.is_some() {
            self.len += 1;
            self.last_key = None;
            self.tap_idx = 0;
        }
    }

    pub fn as_copied_str(&self) -> impl Iterator<Item = char> + '_ {
        self.buffer[..self.len].iter().copied()
    }

    pub fn reset(&mut self) {
        self.buffer = ['\0'; 64];
        self.len = 0;
        self.last_key = None;
        self.tap_idx = 0;
    }
}
