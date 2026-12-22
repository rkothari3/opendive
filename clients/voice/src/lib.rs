#[cfg(windows)]
mod capture;
mod dsp;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use capture::Mic;
pub use dsp::{CHUNK, EchoMode, RATE};
#[cfg(windows)]
pub use win::{Device, Player, input_devices, output_devices, synthesize, voices};
